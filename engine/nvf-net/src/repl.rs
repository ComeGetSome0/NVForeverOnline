//! Online replication's records (docs/design/online-replication.md §6): what the host's
//! world changed, per reference and component, carried on the reliable stream
//! ([`crate::rel`]); the compact stream of moving actors, unreliable, newest wins; the
//! guest's digests of what it holds, for the desync detector (§11); and the script
//! effects the host's scripts asked for (§7). Nothing here knows about the game: the
//! values are what `engine/nvforever/src/replication.rs` reads from and writes to it.
//!
//! An item on the reliable stream is a kind byte, then its records. Little-endian.

use crate::net::Place;
use std::collections::HashMap;

/// Reliable item kinds.
pub mod kind {
    /// Host to guest: changes ([`super::Change`]).
    pub const CHANGES: u8 = 1;
    /// Guest to host: what the guest holds of references ([`super::Digest`]).
    pub const DIGEST: u8 = 2;
    /// Host to guest: script effects ([`super::Effect`]).
    pub const EFFECTS: u8 = 3;
    /// Guest to host: an object the guest's physics moves (held, or falling after a
    /// throw or a drop), with its pose.
    pub const CARRY: u8 = 4;
    /// Both ways: a player's dropped items (queue item 135, [`Loose`]).
    pub const LOOSE: u8 = 5;
    /// Both ways: an online server's shared containers ([`Stash`]).
    pub const STASH: u8 = 6;
    /// Both ways: a player's death and respawn on an online server ([`Life`]).
    pub const LIFE: u8 = 7;
    /// Both ways: an online server's accounts ([`Account`]).
    pub const ACCOUNT: u8 = 8;
    /// Server to client: words for the player's screen ([`pack_notice`]).
    pub const NOTICE: u8 = 9;
    /// Both ways: a player's barter and crafting asked of an online server ([`Trade`]).
    pub const TRADE: u8 = 10;
    /// Both ways: an online server's chat ([`Chat`]).
    pub const CHAT: u8 = 11;
    /// Client to server: what a player staked, won, sold to or bought of another
    /// ([`Wager`]).
    pub const WAGER: u8 = 12;
    /// Both ways: an online server's game master tools ([`Gm`]).
    pub const GM: u8 = 13;
    /// Both ways: an online server's own terminals, their pages drawn by the player's game
    /// ([`Term`]).
    pub const TERM: u8 = 14;
    /// Both ways: a window an online server's script shows ([`Window`], §26.63).
    pub const WINDOW: u8 = 15;
    /// Both ways: an online server's parties ([`Party`], §26.84).
    pub const PARTY: u8 = 16;
    /// Both ways: the players' houses ([`House`], §26.104, §26.119).
    pub const HOUSE: u8 = 17;
    /// Both ways: the players' own factions ([`Faction`], §26.123).
    pub const FACTION: u8 = 18;
}

/// The lane an item goes on (`crate::rel`, online-server.md §26.52): the operations that
/// touch no object's state (chat, notices, the game master's, the parties', barter and crafting, stakes,
/// containers' views and takes, accounts) on their own lane; from the host, a server's
/// plugin list and files on the bulk lane; the object state, the snapshot and everything
/// else (made and dropped items, a death, carried objects, digests) on the state lane, in
/// one order. A client's plugin list stays with its log-in, which the server takes after it.
pub fn lane_of(item: &[u8], from_host: bool) -> crate::rel::Lane {
    use crate::rel::Lane;
    match item {
        [kind::ACCOUNT, 6 | 8, ..] if from_host => Lane::Bulk,
        [kind::CHAT | kind::NOTICE | kind::GM | kind::TRADE | kind::WAGER | kind::STASH | kind::ACCOUNT | kind::TERM | kind::WINDOW | kind::PARTY | kind::HOUSE | kind::FACTION, ..] => Lane::Ops,
        _ => Lane::State,
    }
}

/// A move of a player's items in a game of chance, or between two players (online-server.md
/// §26.6; nvf-play `wager`): `change` of `item` to it (+) or from it (-), 0 a stake lost.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wager {
    pub game: u8,
    pub payer: u8,
    pub place: u32,
    pub item: u32,
    pub change: i32,
    /// The other players in it, by public id (`net::PlayerId`, protocol 183).
    pub with: Vec<crate::net::PlayerId>,
}

/// The most players a [`Wager`] names.
pub const WAGER_WITH: usize = 16;

pub fn pack_wager(w: &Wager) -> Vec<u8> {
    let mut b = vec![kind::WAGER, w.game, w.payer];
    for v in [w.place, w.item, w.change as u32] {
        b.extend_from_slice(&v.to_le_bytes());
    }
    let with = &w.with[..w.with.len().min(WAGER_WITH)];
    b.push(with.len() as u8);
    for w in with {
        b.extend_from_slice(&w.to_le_bytes());
    }
    b
}

pub fn unpack_wager(item: &[u8]) -> Option<Wager> {
    let (&k, rest) = item.split_first()?;
    if k != kind::WAGER {
        return None;
    }
    let mut r = Reader(rest);
    let (game, payer, place, form, change) = (r.u8()?, r.u8()?, r.u32()?, r.u32()?, r.u32()? as i32);
    let n = r.u8()? as usize;
    if n > WAGER_WITH {
        return None;
    }
    let with = (0..n).map(|_| r.u32()).collect::<Option<Vec<_>>>()?;
    (r.0.is_empty() && change != i32::MIN).then_some(Wager { game, payer, place, item: form, change, with })
}

/// An online server's chat (the owner, 2026-12-01): a player says something to every
/// player or to those near it; the server sends each line to whom it is for, with the
/// sayer's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chat {
    /// Client to server: say `text` on `channel` ([`chat_channel`]).
    Say { channel: u8, text: String },
    /// Server to client: `from` said `text` on `channel` (empty `from`: the server).
    Line { channel: u8, from: String, text: String },
}

/// The chat's channels.
pub mod chat_channel {
    /// Every player on the server.
    pub const GLOBAL: u8 = 0;
    /// The players near the sayer.
    pub const NEAR: u8 = 1;
    /// The members of the sayer's faction, wherever they are (§26.129).
    pub const FACTION: u8 = 2;
}

/// The longest chat line, bytes (longer is cut at a character's edge).
pub const CHAT_MAX: usize = 200;
/// The longest name with a chat line, bytes.
const CHAT_NAME_MAX: usize = 48;

/// `s` cut to at most `max` bytes at a character's edge.
fn cut(s: &str, max: usize) -> &str {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub fn pack_chat(m: &Chat) -> Vec<u8> {
    let mut b = vec![kind::CHAT];
    let put = |b: &mut Vec<u8>, s: &str, max: usize| {
        let s = cut(s, max);
        b.push(s.len() as u8);
        b.extend_from_slice(s.as_bytes());
    };
    match m {
        Chat::Say { channel, text } => {
            b.extend_from_slice(&[0, *channel]);
            put(&mut b, text, CHAT_MAX);
        }
        Chat::Line { channel, from, text } => {
            b.extend_from_slice(&[1, *channel]);
            put(&mut b, from, CHAT_NAME_MAX);
            put(&mut b, text, CHAT_MAX);
        }
    }
    b
}

pub fn unpack_chat(item: &[u8]) -> Option<Chat> {
    let (&k, rest) = item.split_first()?;
    if k != kind::CHAT {
        return None;
    }
    let mut r = Reader(rest);
    let (what, channel) = (r.u8()?, r.u8()?);
    let text = |r: &mut Reader, max: usize| -> Option<String> {
        let n = r.u8()? as usize;
        (n <= max).then_some(())?;
        Some(String::from_utf8_lossy(r.take(n)?).into_owned())
    };
    let m = match what {
        0 => Chat::Say { channel, text: text(&mut r, CHAT_MAX)? },
        1 => {
            let from = text(&mut r, CHAT_NAME_MAX)?;
            Chat::Line { channel, from, text: text(&mut r, CHAT_MAX)? }
        }
        _ => return None,
    };
    r.0.is_empty().then_some(m)
}

/// An online server's game master tools (online-server.md §26.26; the owner, 2026-12-05:
/// "for the GM a window with a search over items, and spawn them"): the server says which
/// of its players are game masters, a game master's game asks for items, the server checks
/// and gives them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Gm {
    /// Server to client: whether this player is a game master now.
    Role { admin: bool },
    /// Client to server: give this player `count` of the item `form`.
    Spawn { form: u32, count: i32 },
}

pub fn pack_gm(m: &Gm) -> Vec<u8> {
    let mut b = vec![kind::GM];
    match m {
        Gm::Role { admin } => b.extend_from_slice(&[0, *admin as u8]),
        Gm::Spawn { form, count } => {
            b.push(1);
            b.extend_from_slice(&form.to_le_bytes());
            b.extend_from_slice(&count.to_le_bytes());
        }
    }
    b
}

pub fn unpack_gm(item: &[u8]) -> Option<Gm> {
    let (&k, rest) = item.split_first()?;
    if k != kind::GM {
        return None;
    }
    let mut r = Reader(rest);
    let m = match r.u8()? {
        0 => Gm::Role { admin: r.u8()? != 0 },
        1 => Gm::Spawn { form: r.u32()?, count: r.u32()? as i32 },
        _ => return None,
    };
    r.0.is_empty().then_some(m)
}

/// An online server's parties (online-server.md §23, §26.84; the owner, 2026-12-10): the
/// server owns them. A player's game asks (invite, answer, leave, kick, a ping for its
/// party); the server says what the player's party is, who invites it, where its members
/// are (for its maps: the players' own states reach only those near) and passes a ping on
/// to the party alone. Players are named by their public ids (§26.57).
#[derive(Clone, Debug, PartialEq)]
pub enum Party {
    /// Client to server: invite `player` to this player's party (made by the first
    /// invitation taken).
    Invite { player: crate::net::PlayerId },
    /// Client to server: this player's answer to the invitation it holds.
    Answer { yes: bool },
    /// Client to server: leave the party.
    Leave,
    /// Client to server: the leader sends `player` out of the party.
    Kick { player: crate::net::PlayerId },
    /// A ping (the game's own bytes, at most [`PARTY_PING_MAX`]). Client to server: this
    /// player's, for its party (`from` 0). Server to client: member `from`'s.
    Ping { from: crate::net::PlayerId, blob: Vec<u8> },
    /// Server to client: this player's party, its leader and its members with their
    /// names (the player itself among them); no members: it is in none.
    State { leader: crate::net::PlayerId, members: Vec<(crate::net::PlayerId, String)> },
    /// Server to client: `name` (`by`) invites this player; `by` 0: the invitation it
    /// held is gone (answered, taken back, run out).
    Invited { by: crate::net::PlayerId, name: String },
    /// Server to client: where the party's other members are now.
    Places { places: Vec<PartyPlace> },
}

/// A party's member for the others' maps ([`Party::Places`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartyPlace {
    pub player: crate::net::PlayerId,
    pub place: Place,
    pub feet: [f32; 3],
    pub yaw: f32,
    /// Its health in percent of its full (0 to 100).
    pub health: u8,
}

/// The most members one party's messages carry.
pub const PARTY_MAX: usize = 16;
/// The longest ping a party's message carries (bytes).
pub const PARTY_PING_MAX: usize = 64;

pub fn pack_party(m: &Party) -> Vec<u8> {
    let mut b = vec![kind::PARTY];
    let name = |b: &mut Vec<u8>, n: &str| {
        let n = cut(n, CHAT_NAME_MAX);
        b.push(n.len() as u8);
        b.extend_from_slice(n.as_bytes());
    };
    match m {
        Party::Invite { player } => {
            b.push(0);
            b.extend_from_slice(&player.to_le_bytes());
        }
        Party::Answer { yes } => b.extend_from_slice(&[1, *yes as u8]),
        Party::Leave => b.push(2),
        Party::Kick { player } => {
            b.push(3);
            b.extend_from_slice(&player.to_le_bytes());
        }
        Party::Ping { from, blob } => {
            b.push(4);
            b.extend_from_slice(&from.to_le_bytes());
            let blob = &blob[..blob.len().min(PARTY_PING_MAX)];
            b.push(blob.len() as u8);
            b.extend_from_slice(blob);
        }
        Party::State { leader, members } => {
            b.push(5);
            b.extend_from_slice(&leader.to_le_bytes());
            let members = &members[..members.len().min(PARTY_MAX)];
            b.push(members.len() as u8);
            for (id, n) in members {
                b.extend_from_slice(&id.to_le_bytes());
                name(&mut b, n);
            }
        }
        Party::Invited { by, name: n } => {
            b.push(6);
            b.extend_from_slice(&by.to_le_bytes());
            name(&mut b, n);
        }
        Party::Places { places } => {
            b.push(7);
            let places = &places[..places.len().min(PARTY_MAX)];
            b.push(places.len() as u8);
            for p in places {
                b.extend_from_slice(&p.player.to_le_bytes());
                let (inside, id) = match p.place {
                    Place::Interior(c) => (1u8, c),
                    Place::Exterior(w) => (0u8, w),
                };
                b.push(inside);
                b.extend_from_slice(&id.to_le_bytes());
                for v in p.feet.iter().chain([&p.yaw]) {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b.push(p.health.min(100));
            }
        }
    }
    b
}

pub fn unpack_party(item: &[u8]) -> Option<Party> {
    let (&k, rest) = item.split_first()?;
    if k != kind::PARTY {
        return None;
    }
    let mut r = Reader(rest);
    let name = |r: &mut Reader| -> Option<String> {
        let n = r.u8()? as usize;
        (n <= CHAT_NAME_MAX).then_some(())?;
        Some(String::from_utf8_lossy(r.take(n)?).into_owned())
    };
    let m = match r.u8()? {
        0 => Party::Invite { player: r.u32()? },
        1 => Party::Answer { yes: r.u8()? != 0 },
        2 => Party::Leave,
        3 => Party::Kick { player: r.u32()? },
        4 => {
            let from = r.u32()?;
            let n = r.u8()? as usize;
            (n <= PARTY_PING_MAX).then_some(())?;
            Party::Ping { from, blob: r.take(n)?.to_vec() }
        }
        5 => {
            let leader = r.u32()?;
            let n = r.u8()? as usize;
            (n <= PARTY_MAX).then_some(())?;
            let mut members = Vec::with_capacity(n);
            for _ in 0..n {
                members.push((r.u32()?, name(&mut r)?));
            }
            Party::State { leader, members }
        }
        6 => Party::Invited { by: r.u32()?, name: name(&mut r)? },
        7 => {
            let n = r.u8()? as usize;
            (n <= PARTY_MAX).then_some(())?;
            let mut places = Vec::with_capacity(n);
            for _ in 0..n {
                let player = r.u32()?;
                let inside = r.u8()?;
                let id = r.u32()?;
                let place = match inside {
                    0 => Place::Exterior(id),
                    1 => Place::Interior(id),
                    _ => return None,
                };
                let (feet, yaw) = ([r.f32()?, r.f32()?, r.f32()?], r.f32()?);
                if !feet.iter().chain([&yaw]).all(|v| v.is_finite()) {
                    return None;
                }
                places.push(PartyPlace { player, place, feet, yaw, health: r.u8()?.min(100) });
            }
            Party::Places { places }
        }
        _ => return None,
    };
    r.0.is_empty().then_some(m)
}

/// A window an online server's script shows its player (online-server.md §26.63): the
/// server says what is in it, the client draws it with its own widgets, a press goes back
/// with the window's and button's ids (and the line picked, the words typed). No code
/// travels: the client knows only these few kinds of content.
#[derive(Clone, Debug, PartialEq)]
pub enum Window {
    /// Server to client: show this window (one of that id open before is replaced).
    Show(WindowView),
    /// Server to client: close window `id` (when open).
    Close { id: String },
    /// Client to server: button `button` of window `id` pressed (`selected`: the list's
    /// line picked, from 0; `input`: the words typed, when the window asks for some).
    Press { id: String, button: String, selected: Option<u32>, input: Option<String> },
    /// Server to client: the player's quests kept by the server's scripts, the whole list
    /// (online-server.md §26.218): the Pip-Boy's quest list shows them beside the game's
    /// own. An empty list takes them all away. A game that does not know it drops it.
    Journal(Vec<JournalEntry>),
}

/// A quest of a server's script as the Pip-Boy lists it ([`Window::Journal`]).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct JournalEntry {
    /// The script's own name for it: the same quest keeps its place in the list.
    pub id: String,
    pub name: String,
    /// A few words about it, shown over its objectives (may be empty).
    pub text: String,
    pub state: JournalState,
    /// Its objectives in order: the words, and whether it is done.
    pub objectives: Vec<(String, bool)>,
    /// The places of its objectives still to do, for the maps and the compass (§26.277).
    pub marks: Vec<JournalMark>,
}

/// A place a [`JournalEntry`] leads to.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct JournalMark {
    /// The interior cell it is in, or the worldspace outdoors.
    pub space: u32,
    pub indoors: bool,
    pub pos: [f32; 3],
    /// Who or what is there: the mark goes with it while the player's game knows where it
    /// is, and stays at `pos` otherwise. 0: a place alone.
    pub reference: u32,
}

/// Where a [`JournalEntry`] stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum JournalState {
    #[default]
    Running,
    Completed,
    Failed,
}

/// The most quests a journal carries, objectives a quest, and bytes of a quest's text.
pub const JOURNAL_QUESTS_MAX: usize = 48;
pub const JOURNAL_OBJECTIVES_MAX: usize = 8;
/// The most places of a quest's [design].
pub const JOURNAL_MARKS_MAX: usize = 8;
pub const JOURNAL_TEXT_MAX: usize = 600;

/// What a script's window holds (its sizes are cut at [`WINDOW_TEXT_MAX`] and the like).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct WindowView {
    pub id: String,
    pub title: String,
    pub text: String,
    /// Lines to pick one of (none: no list).
    pub list: Vec<String>,
    /// Buttons: id, label.
    pub buttons: Vec<(String, String)>,
    /// A line to type into, with this hint (none: no line).
    pub input: Option<String>,
    /// The window's pages, over its words: id, label (none: a window of one page). One is
    /// pressed as a button is, by its id; `tab` is the one shown (§26.293).
    pub tabs: Vec<(String, String)>,
    pub tab: u8,
    /// A worldspace's map with marks on it, under the words (§26.293).
    pub map: Option<WindowMap>,
}

/// A map in a window ([`WindowView::map`]): the client draws the worldspace's own World
/// Map picture out of the player's data files, the server says only what is marked on it.
/// What else it may show later (areas, for a capture by squares) goes beside `marks`.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct WindowMap {
    /// The worldspace (a FormID of the load order).
    pub world: u32,
    pub marks: Vec<WindowMark>,
}

/// A place marked on a [`WindowMap`].
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct WindowMark {
    pub name: String,
    /// Lines about it, beside the map.
    pub notes: Vec<String>,
    /// Where it is in the worldspace, whole units.
    pub at: [i32; 2],
    pub tone: MarkTone,
}

/// How a [`WindowMark`] is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MarkTone {
    /// Nobody's.
    #[default]
    Free,
    /// The reader's own side's.
    Own,
    /// Another side's.
    Other,
}

/// The most pages of a window, marks of its map and lines about one.
pub const WINDOW_TABS_MAX: usize = 6;
pub const WINDOW_MARKS_MAX: usize = 32;
pub const WINDOW_NOTES_MAX: usize = 4;

/// The longest id, title, label or list line of a window, bytes.
pub const WINDOW_SHORT_MAX: usize = 120;
/// The longest text of a window, bytes.
pub const WINDOW_TEXT_MAX: usize = 4000;
/// The most lines and buttons of a window.
pub const WINDOW_LINES_MAX: usize = 64;
pub const WINDOW_BUTTONS_MAX: usize = 8;

fn put_str16(b: &mut Vec<u8>, s: &str, max: usize) {
    let s = cut(s, max);
    b.extend_from_slice(&(s.len() as u16).to_le_bytes());
    b.extend_from_slice(s.as_bytes());
}

fn get_str16(r: &mut Reader, max: usize) -> Option<String> {
    let n = r.u16()? as usize;
    (n <= max).then_some(())?;
    Some(String::from_utf8_lossy(r.take(n)?).into_owned())
}

pub fn pack_window(m: &Window) -> Vec<u8> {
    let mut b = vec![kind::WINDOW];
    let short = |b: &mut Vec<u8>, s: &str| put_str16(b, s, WINDOW_SHORT_MAX);
    match m {
        Window::Show(w) => {
            b.push(0);
            short(&mut b, &w.id);
            short(&mut b, &w.title);
            put_str16(&mut b, &w.text, WINDOW_TEXT_MAX);
            let list = &w.list[..w.list.len().min(WINDOW_LINES_MAX)];
            b.push(list.len() as u8);
            for l in list {
                short(&mut b, l);
            }
            let buttons = &w.buttons[..w.buttons.len().min(WINDOW_BUTTONS_MAX)];
            b.push(buttons.len() as u8);
            for (id, label) in buttons {
                short(&mut b, id);
                short(&mut b, label);
            }
            match &w.input {
                Some(h) => {
                    b.push(1);
                    short(&mut b, h);
                }
                None => b.push(0),
            }
            let tabs = &w.tabs[..w.tabs.len().min(WINDOW_TABS_MAX)];
            b.push(tabs.len() as u8);
            for (id, label) in tabs {
                short(&mut b, id);
                short(&mut b, label);
            }
            b.push(w.tab);
            let Some(map) = &w.map else {
                b.push(0);
                return b;
            };
            b.push(1);
            b.extend_from_slice(&map.world.to_le_bytes());
            let marks = &map.marks[..map.marks.len().min(WINDOW_MARKS_MAX)];
            b.push(marks.len() as u8);
            for m in marks {
                short(&mut b, &m.name);
                let notes = &m.notes[..m.notes.len().min(WINDOW_NOTES_MAX)];
                b.push(notes.len() as u8);
                for n in notes {
                    short(&mut b, n);
                }
                for v in m.at {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b.push(match m.tone {
                    MarkTone::Free => 0,
                    MarkTone::Own => 1,
                    MarkTone::Other => 2,
                });
            }
        }
        Window::Close { id } => {
            b.push(1);
            short(&mut b, id);
        }
        Window::Journal(quests) => {
            b.push(4);
            // The quests that fit a window's whole (its parts are put together up to
            // that), in order: those past it are left out.
            let at = b.len();
            b.push(0);
            let mut n = 0u8;
            for q in quests.iter().take(JOURNAL_QUESTS_MAX) {
                let mut e = Vec::new();
                short(&mut e, &q.id);
                short(&mut e, &q.name);
                put_str16(&mut e, &q.text, JOURNAL_TEXT_MAX);
                e.push(match q.state {
                    JournalState::Running => 0,
                    JournalState::Completed => 1,
                    JournalState::Failed => 2,
                });
                let objectives = &q.objectives[..q.objectives.len().min(JOURNAL_OBJECTIVES_MAX)];
                e.push(objectives.len() as u8);
                for (text, done) in objectives {
                    short(&mut e, text);
                    e.push(u8::from(*done));
                }
                let marks = &q.marks[..q.marks.len().min(JOURNAL_MARKS_MAX)];
                e.push(marks.len() as u8);
                for m in marks {
                    e.extend_from_slice(&m.space.to_le_bytes());
                    e.push(u8::from(m.indoors));
                    for v in m.pos {
                        e.extend_from_slice(&v.to_le_bytes());
                    }
                    e.extend_from_slice(&m.reference.to_le_bytes());
                }
                if b.len() + e.len() > WINDOW_WHOLE_MAX - 16 {
                    break;
                }
                b.extend_from_slice(&e);
                n += 1;
            }
            b[at] = n;
        }
        Window::Press { id, button, selected, input } => {
            b.push(2);
            short(&mut b, id);
            short(&mut b, button);
            b.extend_from_slice(&selected.map_or(u32::MAX, |s| s.min(u32::MAX - 1)).to_le_bytes());
            match input {
                Some(t) => {
                    b.push(1);
                    put_str16(&mut b, t, WINDOW_SHORT_MAX * 2);
                }
                None => b.push(0),
            }
        }
    }
    b
}

/// What a part of a window says first: the kind, 3, and 1 for the last part (0: more come).
const WINDOW_PART: usize = 3;
/// The longest window put together from parts, bytes: its longest texts, lines and buttons.
const WINDOW_WHOLE_MAX: usize = 32 * 1024;

/// A window as the items that carry it: one, or parts of it in order where it is longer than
/// one item holds (`crate::rel::ITEM_MAX`, which the queue cuts an item to: a cut window is
/// no window, and a board of ten jobs in Russian was never shown, §26.214). A player's game
/// puts them together ([`WindowParts`]); they go in one lane, so in their order.
pub fn pack_window_items(m: &Window) -> Vec<Vec<u8>> {
    let whole = pack_window(m);
    if whole.len() <= crate::rel::ITEM_MAX {
        return vec![whole];
    }
    let parts = whole.chunks(crate::rel::ITEM_MAX - WINDOW_PART);
    let last = parts.len() - 1;
    parts.enumerate().map(|(i, p)| [&[kind::WINDOW, 3, u8::from(i == last)], p].concat()).collect()
}

/// The parts of a window heard so far ([`pack_window_items`]).
#[derive(Default)]
pub struct WindowParts(Vec<u8>);

impl WindowParts {
    /// Take `item`, when it is a part of a window: the window, once its last part is here.
    /// `None`: no part of one.
    pub fn take(&mut self, item: &[u8]) -> Option<Option<Window>> {
        let [kind::WINDOW, 3, last, part @ ..] = item else { return None };
        self.0.extend_from_slice(part);
        if *last == 0 && self.0.len() <= WINDOW_WHOLE_MAX {
            return Some(None);
        }
        Some(unpack_window(&std::mem::take(&mut self.0)))
    }
}

pub fn unpack_window(item: &[u8]) -> Option<Window> {
    let (&k, rest) = item.split_first()?;
    if k != kind::WINDOW {
        return None;
    }
    let mut r = Reader(rest);
    let short = |r: &mut Reader| get_str16(r, WINDOW_SHORT_MAX);
    let m = match r.u8()? {
        0 => {
            let (id, title) = (short(&mut r)?, short(&mut r)?);
            let text = get_str16(&mut r, WINDOW_TEXT_MAX)?;
            let n = r.u8()? as usize;
            (n <= WINDOW_LINES_MAX).then_some(())?;
            let list = (0..n).map(|_| short(&mut r)).collect::<Option<Vec<_>>>()?;
            let n = r.u8()? as usize;
            (n <= WINDOW_BUTTONS_MAX).then_some(())?;
            let buttons = (0..n).map(|_| Some((short(&mut r)?, short(&mut r)?))).collect::<Option<Vec<_>>>()?;
            let input = match r.u8()? {
                0 => None,
                1 => Some(short(&mut r)?),
                _ => return None,
            };
            let n = r.u8()? as usize;
            (n <= WINDOW_TABS_MAX).then_some(())?;
            let tabs = (0..n).map(|_| Some((short(&mut r)?, short(&mut r)?))).collect::<Option<Vec<_>>>()?;
            let tab = r.u8()?;
            let map = match r.u8()? {
                0 => None,
                1 => {
                    let world = r.u32()?;
                    let n = r.u8()? as usize;
                    (n <= WINDOW_MARKS_MAX).then_some(())?;
                    let mark = |r: &mut Reader| {
                        let name = short(r)?;
                        let n = r.u8()? as usize;
                        (n <= WINDOW_NOTES_MAX).then_some(())?;
                        let notes = (0..n).map(|_| short(r)).collect::<Option<Vec<_>>>()?;
                        let at = [r.u32()? as i32, r.u32()? as i32];
                        let tone = match r.u8()? {
                            0 => MarkTone::Free,
                            1 => MarkTone::Own,
                            2 => MarkTone::Other,
                            _ => return None,
                        };
                        Some(WindowMark { name, notes, at, tone })
                    };
                    Some(WindowMap { world, marks: (0..n).map(|_| mark(&mut r)).collect::<Option<Vec<_>>>()? })
                }
                _ => return None,
            };
            Window::Show(WindowView { id, title, text, list, buttons, input, tabs, tab, map })
        }
        1 => Window::Close { id: short(&mut r)? },
        2 => {
            let (id, button) = (short(&mut r)?, short(&mut r)?);
            let selected = Some(r.u32()?).filter(|s| *s != u32::MAX);
            let input = match r.u8()? {
                0 => None,
                1 => Some(get_str16(&mut r, WINDOW_SHORT_MAX * 2)?),
                _ => return None,
            };
            Window::Press { id, button, selected, input }
        }
        4 => {
            let n = r.u8()? as usize;
            (n <= JOURNAL_QUESTS_MAX).then_some(())?;
            let mut quests = Vec::with_capacity(n);
            for _ in 0..n {
                let (id, name) = (short(&mut r)?, short(&mut r)?);
                let text = get_str16(&mut r, JOURNAL_TEXT_MAX)?;
                let state = match r.u8()? {
                    0 => JournalState::Running,
                    1 => JournalState::Completed,
                    2 => JournalState::Failed,
                    _ => return None,
                };
                let k = r.u8()? as usize;
                (k <= JOURNAL_OBJECTIVES_MAX).then_some(())?;
                let objectives = (0..k)
                    .map(|_| {
                        let t = short(&mut r)?;
                        match r.u8()? {
                            0 => Some((t, false)),
                            1 => Some((t, true)),
                            _ => None,
                        }
                    })
                    .collect::<Option<Vec<_>>>()?;
                let k = r.u8()? as usize;
                (k <= JOURNAL_MARKS_MAX).then_some(())?;
                let marks = (0..k)
                    .map(|_| {
                        let space = r.u32()?;
                        let indoors = match r.u8()? {
                            0 => false,
                            1 => true,
                            _ => return None,
                        };
                        let pos = [r.f32()?, r.f32()?, r.f32()?];
                        pos.iter().all(|v| v.is_finite()).then_some(())?;
                        Some(JournalMark { space, indoors, pos, reference: r.u32()? })
                    })
                    .collect::<Option<Vec<_>>>()?;
                quests.push(JournalEntry { id, name, text, state, objectives, marks });
            }
            Window::Journal(quests)
        }
        _ => return None,
    };
    r.0.is_empty().then_some(m)
}

/// A player's barter and crafting, run by an online server (online-server.md P6): the
/// client asks, the server checks and moves, the client's menu applies it on the answer.
#[derive(Clone, Debug, PartialEq)]
pub enum Trade {
    /// Client to server: barter with `merchant` (its goods in `stock`): the player sells
    /// `sell` and buys `buy` (form, count) and gets `paid` caps (negative: pays them).
    Barter { serial: u32, merchant: u32, stock: u32, sell: Vec<(u32, i32)>, buy: Vec<(u32, i32)>, paid: i32 },
    /// Client to server: make recipe `recipe` `times` times (its ingredients and outputs
    /// as the client's game read them, (form, count) for one making).
    Craft { serial: u32, recipe: u32, times: i32, uses: Vec<(u32, i32)>, makes: Vec<(u32, i32)> },
    /// Server to client: asked thing `serial` done; the client's menu applies it.
    Done { serial: u32 },
    /// Server to client: asked thing `serial` refused (`why` in a few words).
    Refused { serial: u32, why: String },
    /// Client to server: the barter menu with `merchant` opened (its goods in `stock` as
    /// the client's game has them): the server sends the goods it holds and its prices
    /// (online-server.md §26.35).
    Open { merchant: u32, stock: u32 },
    /// Server to client: the prices of a barter with `merchant` (its goods in `stock` on
    /// the server): what one unit of value costs the player (`buy`) and fetches (`sell`).
    Prices { merchant: u32, stock: u32, buy: f32, sell: f32 },
    /// Server to client: the merchant's goods in `stock` were restocked; the view that
    /// follows is the new stock, not another player's barter.
    Restocked { stock: u32 },
    /// Client to server, just before its [`Trade::Barter`] of the same `serial`: which
    /// units that barter sells and buys (online-server.md §26.200), each
    /// [`TradeUnit`]. The server moves and prices those units; a barter without it is
    /// made of any units, at the bounds.
    Units { serial: u32, sold: Vec<TradeUnit>, bought: Vec<TradeUnit> },
}

/// Units of one row of a barter or container menu ([`Trade::Units`], [`Stash::Units`]):
/// the item, how many, their condition times [`crate::net::CONDITION_SCALE`] (-1: none, a
/// whole one) and their mod flags.
pub type TradeUnit = (u32, i32, i32, u8);

/// A unit's condition on the wire ([`TradeUnit`]).
pub fn unit_condition(c: Option<f32>) -> i32 {
    c.map_or(-1, |c| (c.clamp(0.0, 1.0) * crate::net::CONDITION_SCALE).round() as i32)
}

/// A wire condition read back ([`unit_condition`]).
pub fn condition_of_unit(c: i32) -> Option<f32> {
    (c >= 0).then(|| (c as f32 / crate::net::CONDITION_SCALE).clamp(0.0, 1.0))
}


/// Stacks one side of a [`Trade`] carries at most.
pub const TRADE_STACKS: usize = 64;

pub fn pack_trade(m: &Trade) -> Vec<u8> {
    let mut b = vec![kind::TRADE];
    let u = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    let list = |b: &mut Vec<u8>, l: &[(u32, i32)]| {
        let l = &l[..l.len().min(TRADE_STACKS)];
        b.extend_from_slice(&(l.len() as u32).to_le_bytes());
        for (f, n) in l {
            b.extend_from_slice(&f.to_le_bytes());
            b.extend_from_slice(&n.to_le_bytes());
        }
    };
    match m {
        Trade::Barter { serial, merchant, stock, sell, buy, paid } => {
            u(&mut b, 0);
            u(&mut b, *serial);
            u(&mut b, *merchant);
            u(&mut b, *stock);
            list(&mut b, sell);
            list(&mut b, buy);
            u(&mut b, *paid as u32);
        }
        Trade::Craft { serial, recipe, times, uses, makes } => {
            u(&mut b, 1);
            u(&mut b, *serial);
            u(&mut b, *recipe);
            u(&mut b, *times as u32);
            list(&mut b, uses);
            list(&mut b, makes);
        }
        Trade::Done { serial } => {
            u(&mut b, 2);
            u(&mut b, *serial);
        }
        Trade::Refused { serial, why } => {
            u(&mut b, 3);
            u(&mut b, *serial);
            let w = &why.as_bytes()[..why.len().min(120)];
            u(&mut b, w.len() as u32);
            b.extend_from_slice(w);
        }
        Trade::Open { merchant, stock } => {
            u(&mut b, 4);
            u(&mut b, *merchant);
            u(&mut b, *stock);
        }
        Trade::Prices { merchant, stock, buy, sell } => {
            u(&mut b, 5);
            u(&mut b, *merchant);
            u(&mut b, *stock);
            u(&mut b, buy.to_bits());
            u(&mut b, sell.to_bits());
        }
        Trade::Restocked { stock } => {
            u(&mut b, 6);
            u(&mut b, *stock);
        }
        Trade::Units { serial, sold, bought } => {
            u(&mut b, 7);
            u(&mut b, *serial);
            for l in [sold, bought] {
                let l = &l[..l.len().min(TRADE_STACKS)];
                u(&mut b, l.len() as u32);
                for (f, n, c, m) in l {
                    u(&mut b, *f);
                    b.extend_from_slice(&n.to_le_bytes());
                    b.extend_from_slice(&c.to_le_bytes());
                    b.push(*m);
                }
            }
        }
    }
    b
}

pub fn unpack_trade(item: &[u8]) -> Option<Trade> {
    let (&k, rest) = item.split_first()?;
    if k != kind::TRADE {
        return None;
    }
    let mut r = Reader(rest);
    let list = |r: &mut Reader| -> Option<Vec<(u32, i32)>> {
        let n = r.u32()? as usize;
        if n > TRADE_STACKS {
            return None;
        }
        (0..n).map(|_| Some((r.u32()?, r.u32()? as i32))).collect()
    };
    let m = match r.u32()? {
        0 => {
            let (serial, merchant, stock) = (r.u32()?, r.u32()?, r.u32()?);
            let (sell, buy) = (list(&mut r)?, list(&mut r)?);
            Trade::Barter { serial, merchant, stock, sell, buy, paid: r.u32()? as i32 }
        }
        1 => {
            let (serial, recipe, times) = (r.u32()?, r.u32()?, r.u32()? as i32);
            let (uses, makes) = (list(&mut r)?, list(&mut r)?);
            Trade::Craft { serial, recipe, times, uses, makes }
        }
        2 => Trade::Done { serial: r.u32()? },
        3 => {
            let serial = r.u32()?;
            let n = (r.u32()? as usize).min(120);
            Trade::Refused { serial, why: String::from_utf8_lossy(r.take(n)?).into_owned() }
        }
        4 => Trade::Open { merchant: r.u32()?, stock: r.u32()? },
        5 => {
            let (merchant, stock) = (r.u32()?, r.u32()?);
            let (buy, sell) = (f32::from_bits(r.u32()?), f32::from_bits(r.u32()?));
            if !(buy.is_finite() && sell.is_finite() && buy >= 0.0 && sell >= 0.0) {
                return None;
            }
            Trade::Prices { merchant, stock, buy, sell }
        }
        6 => Trade::Restocked { stock: r.u32()? },
        7 => {
            let serial = r.u32()?;
            let units = |r: &mut Reader| -> Option<Vec<TradeUnit>> {
                let n = r.u32()? as usize;
                if n > TRADE_STACKS {
                    return None;
                }
                (0..n).map(|_| Some((r.u32()?, r.u32()? as i32, r.u32()? as i32, r.u8()?))).collect()
            };
            let sold = units(&mut r)?;
            Trade::Units { serial, sold, bought: units(&mut r)? }
        }
        _ => return None,
    };
    Some(m)
}

/// The components of a reference (§6.1).
pub mod comp {
    pub const ENABLED: u8 = 0;
    pub const PLACE: u8 = 1;
    pub const OPEN: u8 = 2;
    pub const LOCK: u8 = 3;
    pub const LIFE: u8 = 4;
    pub const LOOK: u8 = 5;
    pub const EXISTS: u8 = 6;
    pub const ANIM: u8 = 7;
    pub const ITEM: u8 = 8;
    pub const POSE: u8 = 9;
    pub const LIMBS: u8 = 10;
    pub const DAMAGE: u8 = 11;
    pub const ASH: u8 = 12;
    pub const COUNT: usize = 13;
}

/// A component's value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Enabled, and taken away (deleted).
    Enabled { enabled: bool, deleted: bool },
    /// Where it is: its cell (0: a worldspace's persistent reference with none), position,
    /// rotation (radians) and the scale a script set (0: none).
    Place { cell: u32, pos: [f32; 3], rot: [f32; 3], scale: f32 },
    Open(bool),
    /// Locked and the lock's level; `has` false: no lock at all.
    Lock { has: bool, locked: bool, level: u8 },
    /// Dead; the level a script gave it in the host's world (0: its record's; §26.280).
    Life { dead: bool, level: u16 },
    /// What decides how an actor is drawn: its base, the level and rolls its leveled
    /// picks are read with, and what it wears and holds (the host's equipped items).
    Look { base: u32, level: u16, all_levels: bool, rolls: u8, worn: Vec<u32> },
    /// A reference the host's game created (a dynamic FormID): its base and where it
    /// was made.
    Exists { base: u32, cell: u32, pos: [f32; 3], rot: [f32; 3] },
    /// The furniture an actor uses (0: none) and the weapon it holds (0: none), and
    /// whether it is hostile to the players in the host's game (a guest's compass).
    /// `space`: its interior cell, or the worldspace it stands in, in the host's world
    /// (`net::NpcState::space`; 0: not told).
    Anim { furniture: u32, weapon: u32, hostile: bool, space: u32 },
    /// An item a player dropped, lying in the host's world (queue item 135): its base,
    /// how many, and where it was made. Every player sees it and any one can take it.
    /// `mods` and `condition` are its unit's (a modded weapon, a worn armour; §26.41), so
    /// it is drawn modded and comes into the taker's inventory so.
    Item { base: u32, count: i32, cell: u32, pos: [f32; 3], rot: [f32; 3], mods: u8, condition: Option<f32> },
    /// A dead actor's body as it lies at rest in the host's world: per ragdoll body (in
    /// the ragdoll's body order), its bone's place and turn (None: a body without a
    /// pose). A guest lays its copy down in it, at rest, instead of dropping it from a
    /// death pose of its own (playtest 119 items 145 and 161: bodies knelt upright, or
    /// fell from the sky one by one, on a guest that came by after the deaths).
    Pose { bones: Vec<Option<PoseBone>> },
    /// The body parts an actor has lost: GetHitLocation's location, and whether it burst
    /// (online-server.md §26.284). [`Effect::Dismember`] throws the gore as one goes; this is
    /// for who was not there then.
    Limbs { gone: Vec<(i8, bool)> },
    /// How far a destructible thing (a car) is destroyed: its stage counted from 1 (0:
    /// damaged above every stage), whether it is destroyed and whether it burns; `None`:
    /// whole (§26.284).
    Damage(Option<Damage>),
    /// Whether an actor's body is gone to ash or goo (`culled`: not drawn, not solid), and
    /// the pile that lies for it (0: none), which is searched in its stead (§26.311).
    Ash { culled: bool, pile: u32 },
}

/// [`Value::Damage`] of a thing that has taken any.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Damage {
    pub stages: u8,
    pub destroyed: bool,
    pub burning: bool,
}

/// The most gone body parts a [`Value::Limbs`] carries (the hit locations are fewer).
pub const MAX_LIMBS: usize = 32;

/// One ragdoll body of a [`Value::Pose`]: its bone's place (game units, game space) and
/// turn (a unit quaternion x, y, z, w, each times [`PoseBone::Q`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PoseBone {
    pub at: [f32; 3],
    pub turn: [i16; 4],
}

impl PoseBone {
    pub const Q: f32 = 32767.0;

    /// From a unit quaternion (x, y, z, w).
    pub fn new(at: [f32; 3], q: [f32; 4]) -> PoseBone {
        PoseBone { at, turn: q.map(|v| (v.clamp(-1.0, 1.0) * Self::Q).round() as i16) }
    }

    /// The turn as a unit quaternion (x, y, z, w).
    pub fn quat(&self) -> [f32; 4] {
        let q = self.turn.map(|v| f32::from(v) / Self::Q);
        let n = q.iter().map(|v| v * v).sum::<f32>().sqrt();
        if n > 1e-6 {
            q.map(|v| v / n)
        } else {
            [0.0, 0.0, 0.0, 1.0]
        }
    }
}

/// The most ragdoll bodies a [`Value::Pose`] carries.
pub const MAX_POSE_BONES: usize = 64;

impl Value {
    pub fn comp(&self) -> u8 {
        match self {
            Value::Enabled { .. } => comp::ENABLED,
            Value::Place { .. } => comp::PLACE,
            Value::Open(_) => comp::OPEN,
            Value::Lock { .. } => comp::LOCK,
            Value::Life { .. } => comp::LIFE,
            Value::Look { .. } => comp::LOOK,
            Value::Exists { .. } => comp::EXISTS,
            Value::Anim { .. } => comp::ANIM,
            Value::Item { .. } => comp::ITEM,
            Value::Pose { .. } => comp::POSE,
            Value::Limbs { .. } => comp::LIMBS,
            Value::Damage(_) => comp::DAMAGE,
            Value::Ash { .. } => comp::ASH,
        }
    }

    fn write(&self, b: &mut Vec<u8>) {
        match self {
            Value::Enabled { enabled, deleted } => b.push(u8::from(*enabled) | u8::from(*deleted) << 1),
            Value::Place { cell, pos, rot, scale } => {
                b.extend_from_slice(&cell.to_le_bytes());
                for v in pos.iter().chain(rot.iter()).chain(std::iter::once(scale)) {
                    b.extend_from_slice(&v.to_le_bytes());
                }
            }
            Value::Open(o) => b.push(u8::from(*o)),
            Value::Lock { has, locked, level } => {
                b.push(u8::from(*has) | u8::from(*locked) << 1);
                b.push(*level);
            }
            Value::Life { dead, level } => {
                b.push(u8::from(*dead));
                b.extend_from_slice(&level.to_le_bytes());
            }
            Value::Look { base, level, all_levels, rolls, worn } => {
                b.extend_from_slice(&base.to_le_bytes());
                b.extend_from_slice(&level.to_le_bytes());
                b.push(u8::from(*all_levels));
                b.push(*rolls);
                let n = worn.len().min(MAX_WORN);
                b.push(n as u8);
                for w in &worn[..n] {
                    b.extend_from_slice(&w.to_le_bytes());
                }
            }
            Value::Exists { base, cell, pos, rot } => {
                b.extend_from_slice(&base.to_le_bytes());
                b.extend_from_slice(&cell.to_le_bytes());
                for v in pos.iter().chain(rot.iter()) {
                    b.extend_from_slice(&v.to_le_bytes());
                }
            }
            Value::Anim { furniture, weapon, hostile, space } => {
                b.extend_from_slice(&furniture.to_le_bytes());
                b.extend_from_slice(&weapon.to_le_bytes());
                b.push(u8::from(*hostile));
                b.extend_from_slice(&space.to_le_bytes());
            }
            Value::Item { base, count, cell, pos, rot, mods, condition } => {
                b.extend_from_slice(&base.to_le_bytes());
                b.extend_from_slice(&count.to_le_bytes());
                b.extend_from_slice(&cell.to_le_bytes());
                for v in pos.iter().chain(rot.iter()) {
                    b.extend_from_slice(&v.to_le_bytes());
                }
                b.push(*mods);
                b.extend_from_slice(&condition_bits(*condition).to_le_bytes());
            }
            Value::Limbs { gone } => {
                let n = gone.len().min(MAX_LIMBS);
                b.push(n as u8);
                for (location, exploded) in &gone[..n] {
                    b.extend_from_slice(&[*location as u8, u8::from(*exploded)]);
                }
            }
            Value::Damage(d) => match d {
                None => b.push(0),
                Some(d) => b.extend_from_slice(&[1 | u8::from(d.destroyed) << 1 | u8::from(d.burning) << 2, d.stages]),
            },
            Value::Ash { culled, pile } => {
                b.push(u8::from(*culled));
                b.extend_from_slice(&pile.to_le_bytes());
            }
            Value::Pose { bones } => {
                let n = bones.len().min(MAX_POSE_BONES);
                b.push(n as u8);
                for bone in &bones[..n] {
                    match bone {
                        None => b.push(0),
                        Some(p) => {
                            b.push(1);
                            for v in p.at {
                                b.extend_from_slice(&v.to_le_bytes());
                            }
                            for v in p.turn {
                                b.extend_from_slice(&v.to_le_bytes());
                            }
                        }
                    }
                }
            }
        }
    }

    fn read(comp: u8, r: &mut Reader) -> Option<Value> {
        Some(match comp {
            comp::ENABLED => {
                let f = r.u8()?;
                Value::Enabled { enabled: f & 1 != 0, deleted: f & 2 != 0 }
            }
            comp::PLACE => {
                let cell = r.u32()?;
                let pos = [r.f32()?, r.f32()?, r.f32()?];
                let rot = [r.f32()?, r.f32()?, r.f32()?];
                Value::Place { cell, pos, rot, scale: r.f32()? }
            }
            comp::OPEN => Value::Open(r.u8()? != 0),
            comp::LOCK => {
                let f = r.u8()?;
                Value::Lock { has: f & 1 != 0, locked: f & 2 != 0, level: r.u8()? }
            }
            comp::LIFE => Value::Life { dead: r.u8()? != 0, level: r.u16()? },
            comp::LOOK => {
                let base = r.u32()?;
                let level = r.u16()?;
                let all_levels = r.u8()? != 0;
                let rolls = r.u8()?;
                let n = r.u8()? as usize;
                if n > MAX_WORN {
                    return None;
                }
                let worn = (0..n).map(|_| r.u32()).collect::<Option<Vec<_>>>()?;
                Value::Look { base, level, all_levels, rolls, worn }
            }
            comp::EXISTS => {
                let base = r.u32()?;
                let cell = r.u32()?;
                let pos = [r.f32()?, r.f32()?, r.f32()?];
                Value::Exists { base, cell, pos, rot: [r.f32()?, r.f32()?, r.f32()?] }
            }
            comp::ANIM => Value::Anim { furniture: r.u32()?, weapon: r.u32()?, hostile: r.u8()? != 0, space: r.u32()? },
            comp::ITEM => {
                let base = r.u32()?;
                let count = r.u32()? as i32;
                let cell = r.u32()?;
                let pos = [r.f32()?, r.f32()?, r.f32()?];
                let rot = [r.f32()?, r.f32()?, r.f32()?];
                let mods = r.u8()? & 7;
                Value::Item { base, count, cell, pos, rot, mods, condition: condition_of(r.u32()?) }
            }
            comp::LIMBS => {
                let n = r.u8()? as usize;
                if n > MAX_LIMBS {
                    return None;
                }
                Value::Limbs { gone: (0..n).map(|_| Some((r.u8()? as i8, r.u8()? != 0))).collect::<Option<Vec<_>>>()? }
            }
            comp::ASH => Value::Ash { culled: r.u8()? != 0, pile: r.u32()? },
            comp::DAMAGE => {
                let f = r.u8()?;
                Value::Damage(if f & 1 == 0 { None } else { Some(Damage { stages: r.u8()?, destroyed: f & 2 != 0, burning: f & 4 != 0 }) })
            }
            comp::POSE => {
                let n = r.u8()? as usize;
                if n > MAX_POSE_BONES {
                    return None;
                }
                let mut bones = Vec::with_capacity(n);
                for _ in 0..n {
                    bones.push(match r.u8()? {
                        0 => None,
                        1 => {
                            let at = [r.f32()?, r.f32()?, r.f32()?];
                            let turn = [r.u16()? as i16, r.u16()? as i16, r.u16()? as i16, r.u16()? as i16];
                            Some(PoseBone { at, turn })
                        }
                        _ => return None,
                    });
                }
                Value::Pose { bones }
            }
            _ => return None,
        })
    }

    /// A short hash of the value, for digests.
    pub fn hash(&self) -> u32 {
        let mut b = Vec::with_capacity(48);
        b.push(self.comp());
        self.write(&mut b);
        fnv1a(&b)
    }
}

/// The most worn items a look carries.
pub const MAX_WORN: usize = 16;

/// One change: reference `reference`'s component now has `value`.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub reference: u32,
    pub value: Value,
}

/// Pack changes into reliable items of at most `max` bytes each.
pub fn pack_changes(changes: &[Change], max: usize) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut cur = vec![kind::CHANGES];
    let mut rec = Vec::with_capacity(64);
    for c in changes {
        rec.clear();
        rec.extend_from_slice(&c.reference.to_le_bytes());
        rec.push(c.value.comp());
        c.value.write(&mut rec);
        if cur.len() + rec.len() > max && cur.len() > 1 {
            out.push(std::mem::replace(&mut cur, vec![kind::CHANGES]));
        }
        cur.extend_from_slice(&rec);
    }
    if cur.len() > 1 {
        out.push(cur);
    }
    out
}

/// The changes of a [`kind::CHANGES`] item (None: it does not parse).
pub fn unpack_changes(item: &[u8]) -> Option<Vec<Change>> {
    let (&k, rest) = item.split_first()?;
    if k != kind::CHANGES {
        return None;
    }
    let mut r = Reader(rest);
    let mut out = Vec::new();
    while !r.0.is_empty() {
        let reference = r.u32()?;
        let comp = r.u8()?;
        out.push(Change { reference, value: Value::read(comp, &mut r)? });
    }
    Some(out)
}

/// A guest's digest: for each reference, a hash of the components it holds
/// ([`digest_of`]). The host compares with its own and sends again what differs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Digest {
    pub refs: Vec<(u32, u32)>,
}

/// One reference's digest from its components' values (in any order).
pub fn digest_of<'a>(values: impl IntoIterator<Item = &'a Value>) -> u32 {
    let mut hs: Vec<u32> = values.into_iter().map(Value::hash).collect();
    hs.sort_unstable();
    let mut b = Vec::with_capacity(hs.len() * 4);
    for h in hs {
        b.extend_from_slice(&h.to_le_bytes());
    }
    fnv1a(&b)
}

pub fn pack_digest(d: &Digest, max: usize) -> Vec<Vec<u8>> {
    let per = (max - 1) / 8;
    d.refs
        .chunks(per.max(1))
        .map(|c| {
            let mut b = vec![kind::DIGEST];
            for (r, h) in c {
                b.extend_from_slice(&r.to_le_bytes());
                b.extend_from_slice(&h.to_le_bytes());
            }
            b
        })
        .collect()
}

pub fn unpack_digest(item: &[u8]) -> Option<Digest> {
    let (&k, rest) = item.split_first()?;
    if k != kind::DIGEST || rest.len() % 8 != 0 {
        return None;
    }
    let mut r = Reader(rest);
    let mut refs = Vec::new();
    while !r.0.is_empty() {
        refs.push((r.u32()?, r.u32()?));
    }
    Some(Digest { refs })
}

/// An object a guest's physics moves (held with Z or E, or falling after it let go):
/// where its reference is now. The host puts its own copy there, so the host's game and
/// the other guests see the guest carry it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Carry {
    pub reference: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    /// Let go and at rest: the last of this object's poses.
    pub done: bool,
}

pub fn pack_carry(c: &Carry) -> Vec<u8> {
    let mut b = vec![kind::CARRY];
    b.extend_from_slice(&c.reference.to_le_bytes());
    for v in c.pos.iter().chain(c.rot.iter()) {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b.push(c.done as u8);
    b
}

pub fn unpack_carry(item: &[u8]) -> Option<Carry> {
    let (&k, rest) = item.split_first()?;
    if k != kind::CARRY {
        return None;
    }
    let mut r = Reader(rest);
    let reference = r.u32()?;
    let mut f = [0.0f32; 6];
    for v in f.iter_mut() {
        *v = r.f32()?;
    }
    let done = r.u8()? != 0;
    Some(Carry { reference, pos: [f[0], f[1], f[2]], rot: [f[3], f[4], f[5]], done })
}

/// A player's dropped items (queue item 135): the host's world holds the one copy, so a
/// drop shows for everyone and a pickup takes it away for everyone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Loose {
    /// Guest to host: the guest dropped `count` of `base`; its own reference `local` has
    /// come to rest there. The host makes it in its world. `mods` and `condition` are the
    /// dropped unit's, for the server to take that unit off the stand-in (§26.41).
    /// `serial`: the command's own number (§26.46): heard again, it is answered as the
    /// first time and not made again.
    Dropped { serial: u32, local: u32, base: u32, count: i32, cell: u32, pos: [f32; 3], rot: [f32; 3], mods: u8, condition: Option<f32> },
    /// Host to the dropping guest: its `local` reference is `host` in the host's world.
    Made { local: u32, host: u32 },
    /// Guest to host: the guest took the host's `reference` (`serial` as `Dropped`'s).
    Took { serial: u32, reference: u32 },
    /// Host to guest: someone took `reference` first: the guest gives back the `count` of
    /// `base` its own game put in its inventory.
    Refused { reference: u32, base: u32, count: i32 },
}

/// A unit's condition on the wire: its fraction's bits, all ones for none (§26.41).
fn condition_bits(c: Option<f32>) -> u32 {
    c.filter(|c| c.is_finite()).map_or(u32::MAX, |c| c.clamp(0.0, 1.0).to_bits())
}

/// [`condition_bits`] read back.
fn condition_of(bits: u32) -> Option<f32> {
    (bits != u32::MAX).then(|| f32::from_bits(bits)).filter(|c| c.is_finite()).map(|c| c.clamp(0.0, 1.0))
}

pub fn pack_loose(l: &Loose) -> Vec<u8> {
    let mut b = vec![kind::LOOSE];
    // A tag, then whole words.
    let mut u = |v: u32| b.extend_from_slice(&v.to_le_bytes());
    match *l {
        Loose::Dropped { serial, local, base, count, cell, pos, rot, mods, condition } => {
            u(0);
            u(serial);
            u(local);
            u(base);
            u(count as u32);
            u(cell);
            for v in pos.iter().chain(rot.iter()) {
                u(v.to_bits());
            }
            u(u32::from(mods));
            u(condition_bits(condition));
        }
        Loose::Made { local, host } => {
            u(1);
            u(local);
            u(host);
        }
        Loose::Took { serial, reference } => {
            u(2);
            u(serial);
            u(reference);
        }
        Loose::Refused { reference, base, count } => {
            u(3);
            u(reference);
            u(base);
            u(count as u32);
        }
    }
    b
}

pub fn unpack_loose(item: &[u8]) -> Option<Loose> {
    let (&k, rest) = item.split_first()?;
    if k != kind::LOOSE {
        return None;
    }
    let mut r = Reader(rest);
    Some(match r.u32()? {
        0 => {
            let (serial, local, base, count, cell) = (r.u32()?, r.u32()?, r.u32()?, r.u32()? as i32, r.u32()?);
            let pos = [r.f32()?, r.f32()?, r.f32()?];
            let rot = [r.f32()?, r.f32()?, r.f32()?];
            let mods = (r.u32()? & 7) as u8;
            Loose::Dropped { serial, local, base, count, cell, pos, rot, mods, condition: condition_of(r.u32()?) }
        }
        1 => Loose::Made { local: r.u32()?, host: r.u32()? },
        2 => Loose::Took { serial: r.u32()?, reference: r.u32()? },
        3 => Loose::Refused { reference: r.u32()?, base: r.u32()?, count: r.u32()? as i32 },
        _ => return None,
    })
}

/// An online server's shared containers (docs/design/online-server.md §18.1, D10): every
/// container and body is one, in the server's world; whoever takes an item first has it.
/// A client's menu moves items in its own game at once and tells the server, which
/// answers with the container as it now is, or gives a move back.
#[derive(Clone, Debug, PartialEq)]
pub enum Stash {
    /// Client to server: the player opened `container`'s menu: its contents now, and
    /// again each time they change while it is open.
    Open { container: u32 },
    /// Client to server: the menu closed.
    Close { container: u32 },
    /// Client to server: the player took `count` of `item` (its own game moved it).
    /// `serial`: the command's own number (§26.46): heard again, it is answered as the
    /// first time ([`Stash::Refused`] again, or nothing) and not made again.
    Take { serial: u32, container: u32, item: u32, count: i32 },
    /// Client to server: the player put `count` of `item` in (`serial` as `Take`'s).
    Put { serial: u32, container: u32, item: u32, count: i32 },
    /// Server to client: page `page` of `pages` of `container`'s contents as of `serial`
    /// (form, count), at most [`STASH_PAGE`] a page.
    View { container: u32, serial: u32, page: u16, pages: u16, items: Vec<(u32, i32)> },
    /// Server to client: a move it did not take: `count` of `item` goes back, out of the
    /// player's inventory (`put` false: a take) or into it (`put` true). `gone`: another
    /// player took it first; else the player was out of reach.
    Refused { container: u32, item: u32, count: i32, put: bool, gone: bool },
    /// Client to server: the player, sneaking, would take `count` of `item` from `victim`'s
    /// pocket (`put`: place it there). Nothing moved in its game yet.
    Steal { serial: u32, victim: u32, item: u32, count: i32, put: bool },
    /// Server to client: what came of the asked steal `serial` ([`stolen`]).
    Stolen { serial: u32, how: u8 },
    /// Server to client: page `page` of `pages` of a container's or a body's contents near
    /// the player, whose menu is not open (online-server.md §26.65): sent when the player
    /// comes near and again whenever they changed, so its game knows what lies there
    /// (the crosshair's "[Empty]", Quick Loot) without opening it. As [`Stash::View`]'s.
    Glance { container: u32, serial: u32, page: u16, pages: u16, items: Vec<(u32, i32)> },
    /// Which units, either way (online-server.md §26.200), each a [`TradeUnit`]. Server
    /// to client, before the pages of the [`Stash::View`] of the same `serial`: the units
    /// of `container` that are not plain (a condition, mods), so its menu lists them as
    /// the server holds them; more than one message for many. Client to server, before
    /// its [`Stash::Take`] or [`Stash::Put`] of the same `serial`: the units it moved.
    Units { container: u32, serial: u32, units: Vec<TradeUnit> },
    /// Server to client, before the units and pages of the [`Stash::View`] of the same
    /// `serial` (online-server.md §26.221): the last of this player's [`Stash::Take`] and
    /// [`Stash::Put`] serials the server had made or refused when it read the contents
    /// (0: none yet). A view older than the player's own moves is not taken as another
    /// player's: its game keeps those moves on top of it until a view that has them.
    Seen { container: u32, serial: u32, upto: u32 },
}

/// What came of a [`Stash::Steal`].
pub mod stolen {
    /// Unnoticed: the server moved it, the client's game does.
    pub const DONE: u8 = 0;
    /// The victim noticed; nothing moved.
    pub const CAUGHT: u8 = 1;
    /// The server does not allow it (out of reach, not sneaking, no such item there).
    pub const REFUSED: u8 = 2;
    /// The victim has caught this player before.
    pub const CAUGHT_BEFORE: u8 = 3;
}

/// Stacks one [`Stash::View`] page carries at most (8 bytes each).
pub const STASH_PAGE: usize = 96;

pub fn pack_stash(m: &Stash) -> Vec<u8> {
    let mut b = vec![kind::STASH];
    let mut u = |v: u32| b.extend_from_slice(&v.to_le_bytes());
    match m {
        Stash::Open { container } => {
            u(0);
            u(*container);
        }
        Stash::Close { container } => {
            u(1);
            u(*container);
        }
        Stash::Take { serial, container, item, count } => {
            u(2);
            u(*serial);
            u(*container);
            u(*item);
            u(*count as u32);
        }
        Stash::Put { serial, container, item, count } => {
            u(3);
            u(*serial);
            u(*container);
            u(*item);
            u(*count as u32);
        }
        Stash::Units { container, serial, units } => {
            u(9);
            u(*container);
            u(*serial);
            let l = &units[..units.len().min(TRADE_STACKS)];
            u(l.len() as u32);
            for (f, n, c, m) in l {
                u(*f);
                u(*n as u32);
                u(*c as u32);
                u(u32::from(*m));
            }
        }
        Stash::View { container, serial, page, pages, items } | Stash::Glance { container, serial, page, pages, items } => {
            u(if matches!(m, Stash::View { .. }) { 4 } else { 8 });
            u(*container);
            u(*serial);
            u(u32::from(*page) | (u32::from(*pages) << 16));
            let items = &items[..items.len().min(STASH_PAGE)];
            u(items.len() as u32);
            for (item, count) in items {
                u(*item);
                u(*count as u32);
            }
        }
        Stash::Refused { container, item, count, put, gone } => {
            u(5);
            u(*container);
            u(*item);
            u(*count as u32);
            u(u32::from(*put) | u32::from(*gone) << 1);
        }
        Stash::Steal { serial, victim, item, count, put } => {
            u(6);
            u(*serial);
            u(*victim);
            u(*item);
            u(*count as u32);
            u(u32::from(*put));
        }
        Stash::Stolen { serial, how } => {
            u(7);
            u(*serial);
            u(u32::from(*how));
        }
        Stash::Seen { container, serial, upto } => {
            u(10);
            u(*container);
            u(*serial);
            u(*upto);
        }
    }
    b
}

pub fn unpack_stash(item: &[u8]) -> Option<Stash> {
    let (&k, rest) = item.split_first()?;
    if k != kind::STASH {
        return None;
    }
    let mut r = Reader(rest);
    let m = match r.u32()? {
        0 => Stash::Open { container: r.u32()? },
        1 => Stash::Close { container: r.u32()? },
        2 => Stash::Take { serial: r.u32()?, container: r.u32()?, item: r.u32()?, count: r.u32()? as i32 },
        3 => Stash::Put { serial: r.u32()?, container: r.u32()?, item: r.u32()?, count: r.u32()? as i32 },
        k @ (4 | 8) => {
            let (container, serial, pp, n) = (r.u32()?, r.u32()?, r.u32()?, r.u32()? as usize);
            let (page, pages) = ((pp & 0xFFFF) as u16, (pp >> 16) as u16);
            if n > STASH_PAGE || page >= pages {
                return None;
            }
            let items = (0..n).map(|_| Some((r.u32()?, r.u32()? as i32))).collect::<Option<Vec<_>>>()?;
            if k == 4 {
                Stash::View { container, serial, page, pages, items }
            } else {
                Stash::Glance { container, serial, page, pages, items }
            }
        }
        5 => {
            let (container, item, count, flags) = (r.u32()?, r.u32()?, r.u32()? as i32, r.u32()?);
            Stash::Refused { container, item, count, put: flags & 1 != 0, gone: flags & 2 != 0 }
        }
        6 => Stash::Steal { serial: r.u32()?, victim: r.u32()?, item: r.u32()?, count: r.u32()? as i32, put: r.u32()? != 0 },
        7 => Stash::Stolen { serial: r.u32()?, how: u8::try_from(r.u32()?).ok()? },
        9 => {
            let (container, serial, n) = (r.u32()?, r.u32()?, r.u32()? as usize);
            if n > TRADE_STACKS {
                return None;
            }
            let units = (0..n).map(|_| Some((r.u32()?, r.u32()? as i32, r.u32()? as i32, u8::try_from(r.u32()?).ok()?))).collect::<Option<Vec<_>>>()?;
            Stash::Units { container, serial, units }
        }
        10 => Stash::Seen { container: r.u32()?, serial: r.u32()?, upto: r.u32()? },
        _ => return None,
    };
    r.0.is_empty().then_some(m)
}

/// `items` as the pages of one [`Stash::View`] (one empty page for an empty container).
pub fn stash_pages(container: u32, serial: u32, items: &[(u32, i32)]) -> Vec<Stash> {
    let chunks: Vec<&[(u32, i32)]> = if items.is_empty() { vec![&[]] } else { items.chunks(STASH_PAGE).collect() };
    let pages = chunks.len() as u16;
    chunks.into_iter().enumerate().map(|(i, c)| Stash::View { container, serial, page: i as u16, pages, items: c.to_vec() }).collect()
}

/// `items` as the pages of one [`Stash::Glance`] (one empty page for an empty container).
pub fn glance_pages(container: u32, serial: u32, items: &[(u32, i32)]) -> Vec<Stash> {
    stash_pages(container, serial, items)
        .into_iter()
        .map(|p| match p {
            Stash::View { container, serial, page, pages, items } => Stash::Glance { container, serial, page, pages, items },
            other => other,
        })
        .collect()
}

/// A player's death and respawn on an online server (docs/design/online-server.md §11.1,
/// D5): its body is a container where it fell, with everything it carried; it comes back at
/// a spawn point with the server's starting kit.
#[derive(Clone, Debug, PartialEq)]
pub enum Life {
    /// Client to server: this player died here (cell, feet, heading in radians).
    Fell { cell: u32, pos: [f32; 3], yaw: f32 },
    /// Server to client: its body is `container`; the client puts what it carried in it
    /// ([`Stash::Put`]). `points`: the spawn points' names, nearest first (at most
    /// [`POINTS_MAX`], each at most [`POINT_NAME_MAX`] bytes). `wait`: the seconds its
    /// player waits before the server brings it back (the server's `respawn-seconds`).
    Body { container: u32, points: Vec<String>, wait: u16 },
    /// Client to server: the player asks to come back at `choice` of the points offered.
    /// No longer acted on: the server brings a dead player back itself when its wait is
    /// over, and the game does not send this (online-server.md §26.114); kept so that the
    /// wire stays as it was (netbot's `respawn` still sends it, to no effect).
    Respawn { choice: u8 },
    /// Server to client: come back here (an exterior's worldspace, or 0 and an interior
    /// cell), with `kit` (form, count; at most [`KIT_MAX`]).
    SpawnAt { world: u32, interior: u32, pos: [f32; 3], yaw: f32, kit: Vec<(u32, i32)> },
}

/// Stacks a [`Life::SpawnAt`] kit carries at most.
pub const KIT_MAX: usize = 64;
/// Spawn point names a [`Life::Body`] carries at most, and the longest (bytes).
pub const POINTS_MAX: usize = 16;
pub const POINT_NAME_MAX: usize = 64;

pub fn pack_life(m: &Life) -> Vec<u8> {
    let mut b = vec![kind::LIFE];
    let u = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    match m {
        Life::Fell { cell, pos, yaw } => {
            u(&mut b, 0);
            u(&mut b, *cell);
            for v in pos.iter().chain(std::iter::once(yaw)) {
                u(&mut b, v.to_bits());
            }
        }
        Life::Body { container, points, wait } => {
            u(&mut b, 1);
            u(&mut b, *container);
            b.extend_from_slice(&wait.to_le_bytes());
            let points: Vec<&String> = points.iter().filter(|p| p.len() <= POINT_NAME_MAX).take(POINTS_MAX).collect();
            u(&mut b, points.len() as u32);
            for p in points {
                b.push(p.len() as u8);
                b.extend_from_slice(p.as_bytes());
            }
        }
        Life::Respawn { choice } => {
            u(&mut b, 2);
            b.push(*choice);
        }
        Life::SpawnAt { world, interior, pos, yaw, kit } => {
            u(&mut b, 3);
            u(&mut b, *world);
            u(&mut b, *interior);
            for v in pos.iter().chain(std::iter::once(yaw)) {
                u(&mut b, v.to_bits());
            }
            let kit = &kit[..kit.len().min(KIT_MAX)];
            u(&mut b, kit.len() as u32);
            for (item, count) in kit {
                u(&mut b, *item);
                u(&mut b, *count as u32);
            }
        }
    }
    b
}

pub fn unpack_life(item: &[u8]) -> Option<Life> {
    let (&k, rest) = item.split_first()?;
    if k != kind::LIFE {
        return None;
    }
    let mut r = Reader(rest);
    let m = match r.u32()? {
        0 => Life::Fell { cell: r.u32()?, pos: [r.f32()?, r.f32()?, r.f32()?], yaw: r.f32()? },
        1 => {
            let (container, wait, n) = (r.u32()?, u16::from_le_bytes([r.u8()?, r.u8()?]), r.u32()? as usize);
            if n > POINTS_MAX {
                return None;
            }
            let mut points = Vec::with_capacity(n);
            for _ in 0..n {
                let len = r.u8()? as usize;
                if len > POINT_NAME_MAX {
                    return None;
                }
                points.push(String::from_utf8_lossy(r.take(len)?).into_owned());
            }
            Life::Body { container, points, wait }
        }
        2 => Life::Respawn { choice: r.u8()? },
        3 => {
            let (world, interior, pos, yaw) = (r.u32()?, r.u32()?, [r.f32()?, r.f32()?, r.f32()?], r.f32()?);
            let n = r.u32()? as usize;
            if n > KIT_MAX {
                return None;
            }
            let kit = (0..n).map(|_| Some((r.u32()?, r.u32()? as i32))).collect::<Option<Vec<_>>>()?;
            Life::SpawnAt { world, interior, pos, yaw, kit }
        }
        _ => return None,
    };
    r.0.is_empty().then_some(m)
}

/// An online server's accounts (docs/design/online-server.md §17.2, phase A1): only on the
/// encrypted link (`crate::secure`).
#[derive(Clone, Debug, PartialEq)]
pub enum Account {
    /// Client to server: make an account and log in to it. `lang`: the language its game
    /// shows (`fnv_util::words::language`, protocol 185), the one the server's own pages
    /// are written in for it.
    Register { name: String, password: String, lang: String },
    /// Client to server: log in (`lang` as [`Account::Register`]'s).
    LogIn { name: String, password: String, lang: String },
    /// Server to client: logged in to `name` (its case as kept), or `why` not (`name`
    /// empty), in words to show.
    Answer { name: String, why: String },
    /// Client to server: part `index` of `total` of the new character's sheet (`serial`;
    /// `fnv_game::chargen::Sheet` as JSON, packed by `crate::parts`), §17.3.
    SheetPart { serial: u32, index: u16, total: u16, bytes: Vec<u8> },
    /// Server to client: the sheet is taken (`why` empty), or why not.
    SheetAnswer { why: String },
    /// Client to server: part `index` of `total` of the plugins its game loads (`serial`;
    /// nvforever `online::plugins`' list with each file's size and SHA-256, packed by
    /// `crate::parts`), before its log-in.
    PluginsPart { serial: u32, index: u16, total: u16, bytes: Vec<u8> },
    /// Server to client: part `index` of `total` of the server's plugins (`serial`;
    /// nvforever `online::plugins::Manifest`, packed by `crate::parts`), sent once its
    /// stream starts, before any log-in (protocol 169).
    ManifestPart { serial: u32, index: u16, total: u16, bytes: Vec<u8> },
    /// Client to server: send plugin `file` (its place in the manifest) from byte `offset`
    /// on, a window of it (nvforever `online::plugin_sync`).
    FileAsk { file: u16, offset: u64 },
    /// Server to client: `bytes` of plugin `file` from byte `offset`, at most
    /// [`FILE_CHUNK`] of them.
    FileChunk { file: u16, offset: u64, bytes: Vec<u8> },
}

/// The most bytes of a plugin one [`Account::FileChunk`] carries (a reliable item holds
/// `crate::rel::ITEM_MAX`).
pub const FILE_CHUNK: usize = 1024;

/// The longest name, password and answer an [`Account`] message carries (bytes).
pub const ACCOUNT_TEXT_MAX: usize = 240;

/// The longest language id a log-in carries (bytes; ASCII ids, `en`, `pt-BR`).
pub const LANG_MAX: usize = 16;

pub fn pack_account(m: &Account) -> Vec<u8> {
    let mut b = vec![kind::ACCOUNT];
    let text = |b: &mut Vec<u8>, t: &str| {
        let t = &t.as_bytes()[..t.len().min(ACCOUNT_TEXT_MAX)];
        b.push(t.len() as u8);
        b.extend_from_slice(t);
    };
    match m {
        Account::Register { name, password, lang } => {
            b.push(0);
            text(&mut b, name);
            text(&mut b, password);
            text(&mut b, &lang[..lang.len().min(LANG_MAX)]);
        }
        Account::LogIn { name, password, lang } => {
            b.push(1);
            text(&mut b, name);
            text(&mut b, password);
            text(&mut b, &lang[..lang.len().min(LANG_MAX)]);
        }
        Account::Answer { name, why } => {
            b.push(2);
            text(&mut b, name);
            text(&mut b, why);
        }
        Account::SheetPart { serial, index, total, bytes } | Account::PluginsPart { serial, index, total, bytes } | Account::ManifestPart { serial, index, total, bytes } => {
            b.push(match m {
                Account::SheetPart { .. } => 3,
                Account::PluginsPart { .. } => 5,
                _ => 6,
            });
            b.extend_from_slice(&serial.to_le_bytes());
            b.extend_from_slice(&index.to_le_bytes());
            b.extend_from_slice(&total.to_le_bytes());
            let n = bytes.len().min(u16::MAX as usize);
            b.extend_from_slice(&(n as u16).to_le_bytes());
            b.extend_from_slice(&bytes[..n]);
        }
        Account::SheetAnswer { why } => {
            b.push(4);
            text(&mut b, why);
        }
        Account::FileAsk { file, offset } => {
            b.push(7);
            b.extend_from_slice(&file.to_le_bytes());
            b.extend_from_slice(&offset.to_le_bytes());
        }
        Account::FileChunk { file, offset, bytes } => {
            b.push(8);
            b.extend_from_slice(&file.to_le_bytes());
            b.extend_from_slice(&offset.to_le_bytes());
            let n = bytes.len().min(FILE_CHUNK);
            b.extend_from_slice(&(n as u16).to_le_bytes());
            b.extend_from_slice(&bytes[..n]);
        }
    }
    b
}

pub fn unpack_account(item: &[u8]) -> Option<Account> {
    let (&k, rest) = item.split_first()?;
    if k != kind::ACCOUNT {
        return None;
    }
    let mut r = Reader(rest);
    let tag = r.u8()?;
    fn text(r: &mut Reader) -> Option<String> {
        let n = r.u8()? as usize;
        if n > ACCOUNT_TEXT_MAX {
            return None;
        }
        String::from_utf8(r.take(n)?.to_vec()).ok()
    }
    let m = match tag {
        0..=2 => {
            let (a, b) = (text(&mut r)?, text(&mut r)?);
            match tag {
                0 => Account::Register { name: a, password: b, lang: text(&mut r)? },
                1 => Account::LogIn { name: a, password: b, lang: text(&mut r)? },
                _ => Account::Answer { name: a, why: b },
            }
        }
        3 | 5 | 6 => {
            let (serial, index, total, n) = (r.u32()?, r.u16()?, r.u16()?, r.u16()? as usize);
            let bytes = r.take(n)?.to_vec();
            match tag {
                3 => Account::SheetPart { serial, index, total, bytes },
                5 => Account::PluginsPart { serial, index, total, bytes },
                _ => Account::ManifestPart { serial, index, total, bytes },
            }
        }
        4 => Account::SheetAnswer { why: text(&mut r)? },
        7 | 8 => {
            let file = r.u16()?;
            let offset = r.take(8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default()))?;
            if tag == 7 {
                Account::FileAsk { file, offset }
            } else {
                let n = r.u16()? as usize;
                if n > FILE_CHUNK {
                    return None;
                }
                Account::FileChunk { file, offset, bytes: r.take(n)?.to_vec() }
            }
        }
        _ => return None,
    };
    r.0.is_empty().then_some(m)
}

/// An online server's houses for players (online-server.md §26.104; the owner, 2026-12-11):
/// a house's door is shut by a lock only a key opens, and no key is an item: the server
/// tells each player which of those doors it lets it through.
#[derive(Clone, Debug, PartialEq)]
pub enum House {
    /// Server to client: every door (a reference) the server lets this player through
    /// now, though its lock is shut; none: no door. Sent whenever the list changes.
    Doors { doors: Vec<u32> },
    /// Server to client: one house as this player reads it at its door ([`HouseCard`];
    /// §26.119). Sent to a player come into the world and whenever the card changes.
    Card(HouseCard),
    /// Client to server: this player buys house `id` (a [`HouseCard::id`]), standing at
    /// its door. The server answers with the house's new card, or in words when it refuses.
    Buy { id: u16 },
    /// Server to client: a part of what a house's owner builds inside it (§26.131): the
    /// things from number `first` on of `total`, and the turn step in degrees. A game
    /// holds the catalogue once it has all `total`.
    Catalog { first: u16, total: u16, step: u8, items: Vec<BuildItem> },
    /// Client to server: this player builds thing `item` of the catalogue at `pos`,
    /// heading `yaw` (radians), in the house it stands in. The server answers in words.
    Place { item: u16, pos: [f32; 3], yaw: f32 },
    /// Client to server: this player takes the built thing `reference` away.
    Remove { reference: u32 },
    /// Server to client: the houses' interior cells this player builds in (§26.136), told
    /// when they change: its placing mode draws the preview green there, red elsewhere.
    Mine { cells: Vec<u32> },
}

/// A house as one player reads it at its door (the panel under the crosshair, nvf-play
/// `online::houses`; the owner, 2026-12-13: the price and what there is to know as a part
/// of the screen, bought there; a house with an owner: only its name).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HouseCard {
    /// The house's number on this server, the same while the server runs.
    pub id: u16,
    /// Its doors outside (references): the panel shows on any of them.
    pub doors: Vec<u32>,
    pub title: String,
    /// Caps, once; and caps for each period of `days` days.
    pub price: u32,
    pub upkeep: u32,
    pub days: u16,
    /// Its owner's name; empty: for sale.
    pub owner: String,
    /// What this player is to it ([`HOUSE_STRANGER`], [`HOUSE_OWNER`], [`HOUSE_GUEST`]).
    pub role: u8,
    /// The owner's: whole days of upkeep paid ahead, by its account too; negative: not paid, that many days
    /// before the house is lost. Zero for anyone else.
    pub left: i16,
}

/// A thing to build, as a player's game is told of it ([`House::Catalog`]): its base
/// object (for the preview's model), its price in caps and its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildItem {
    pub base: u32,
    pub price: u32,
    pub name: String,
    /// Where the placing mode lists it, its levels parted by " > " (§26.136).
    pub category: String,
}

/// The most things one [`House::Catalog`] carries (an item stays under
/// `crate::rel::ITEM_MAX`), and the longest name of one (bytes).
pub const BUILD_ITEMS_MAX: usize = 16;
pub const BUILD_NAME_MAX: usize = 40;
/// The most cells one [`House::Mine`] names.
pub const BUILD_CELLS_MAX: usize = 32;

/// [`HouseCard::role`]: nobody to this house; its owner; one its owner lets in (a guest,
/// or a member of its party).
pub const HOUSE_STRANGER: u8 = 0;
pub const HOUSE_OWNER: u8 = 1;
pub const HOUSE_GUEST: u8 = 2;

/// The most doors one [`House::Doors`] carries.
pub const HOUSE_DOORS_MAX: usize = 64;
/// The most doors a [`HouseCard`] names, and the longest title and owner's name (bytes).
pub const HOUSE_CARD_DOORS_MAX: usize = 8;
pub const HOUSE_TEXT_MAX: usize = 64;

pub fn pack_house(m: &House) -> Vec<u8> {
    let mut b = vec![kind::HOUSE];
    match m {
        House::Doors { doors } => {
            b.push(0);
            let doors = &doors[..doors.len().min(HOUSE_DOORS_MAX)];
            b.push(doors.len() as u8);
            for d in doors {
                b.extend_from_slice(&d.to_le_bytes());
            }
        }
        House::Card(c) => {
            b.push(1);
            b.extend_from_slice(&c.id.to_le_bytes());
            let doors = &c.doors[..c.doors.len().min(HOUSE_CARD_DOORS_MAX)];
            b.push(doors.len() as u8);
            for d in doors {
                b.extend_from_slice(&d.to_le_bytes());
            }
            put_str16(&mut b, &c.title, HOUSE_TEXT_MAX);
            b.extend_from_slice(&c.price.to_le_bytes());
            b.extend_from_slice(&c.upkeep.to_le_bytes());
            b.extend_from_slice(&c.days.to_le_bytes());
            put_str16(&mut b, &c.owner, HOUSE_TEXT_MAX);
            b.push(c.role);
            b.extend_from_slice(&c.left.to_le_bytes());
        }
        House::Buy { id } => {
            b.push(2);
            b.extend_from_slice(&id.to_le_bytes());
        }
        House::Catalog { first, total, step, items } => {
            b.push(3);
            b.extend_from_slice(&first.to_le_bytes());
            b.extend_from_slice(&total.to_le_bytes());
            b.push(*step);
            let items = &items[..items.len().min(BUILD_ITEMS_MAX)];
            b.push(items.len() as u8);
            for i in items {
                b.extend_from_slice(&i.base.to_le_bytes());
                b.extend_from_slice(&i.price.to_le_bytes());
                put_str16(&mut b, &i.name, BUILD_NAME_MAX);
                put_str16(&mut b, &i.category, BUILD_NAME_MAX);
            }
        }
        House::Place { item, pos, yaw } => {
            b.push(4);
            b.extend_from_slice(&item.to_le_bytes());
            for v in pos.iter().chain([yaw]) {
                b.extend_from_slice(&v.to_le_bytes());
            }
        }
        House::Remove { reference } => {
            b.push(5);
            b.extend_from_slice(&reference.to_le_bytes());
        }
        House::Mine { cells } => {
            b.push(6);
            let cells = &cells[..cells.len().min(BUILD_CELLS_MAX)];
            b.push(cells.len() as u8);
            for c in cells {
                b.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    b
}

pub fn unpack_house(item: &[u8]) -> Option<House> {
    let (&k, rest) = item.split_first()?;
    if k != kind::HOUSE {
        return None;
    }
    let mut r = Reader(rest);
    let m = match r.u8()? {
        0 => {
            let n = r.u8()? as usize;
            (n <= HOUSE_DOORS_MAX).then_some(())?;
            let mut doors = Vec::with_capacity(n);
            for _ in 0..n {
                doors.push(r.u32()?);
            }
            House::Doors { doors }
        }
        1 => {
            let id = r.u16()?;
            let n = r.u8()? as usize;
            (n <= HOUSE_CARD_DOORS_MAX).then_some(())?;
            let mut doors = Vec::with_capacity(n);
            for _ in 0..n {
                doors.push(r.u32()?);
            }
            let title = get_str16(&mut r, HOUSE_TEXT_MAX)?;
            let (price, upkeep, days) = (r.u32()?, r.u32()?, r.u16()?);
            let owner = get_str16(&mut r, HOUSE_TEXT_MAX)?;
            let role = r.u8()?;
            (role <= HOUSE_GUEST).then_some(())?;
            House::Card(HouseCard { id, doors, title, price, upkeep, days, owner, role, left: r.u16()? as i16 })
        }
        2 => House::Buy { id: r.u16()? },
        3 => {
            let (first, total, step) = (r.u16()?, r.u16()?, r.u8()?);
            let n = r.u8()? as usize;
            (n <= BUILD_ITEMS_MAX).then_some(())?;
            let mut items = Vec::with_capacity(n);
            for _ in 0..n {
                let (base, price) = (r.u32()?, r.u32()?);
                let name = get_str16(&mut r, BUILD_NAME_MAX)?;
                items.push(BuildItem { base, price, name, category: get_str16(&mut r, BUILD_NAME_MAX)? });
            }
            House::Catalog { first, total, step, items }
        }
        4 => {
            let item = r.u16()?;
            let (pos, yaw) = ([r.f32()?, r.f32()?, r.f32()?], r.f32()?);
            (pos.iter().chain([&yaw]).all(|v| v.is_finite())).then_some(())?;
            House::Place { item, pos, yaw }
        }
        5 => House::Remove { reference: r.u32()? },
        6 => {
            let n = r.u8()? as usize;
            (n <= BUILD_CELLS_MAX).then_some(())?;
            let mut cells = Vec::with_capacity(n);
            for _ in 0..n {
                cells.push(r.u32()?);
            }
            House::Mine { cells }
        }
        _ => return None,
    };
    r.0.is_empty().then_some(m)
}

/// The players' own factions on an online server (online-server.md §26.123; the owner,
/// 2026-12-13): the server owns them and shows their window itself ([`Window`]); a
/// player's game only asks for that window and is told which faction each player it may
/// see is of, for the line over its name tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Faction {
    /// Client to server: show this player the factions' window (its faction's, or the one
    /// a faction is founded in).
    Open,
    /// Server to client: `player` is of the faction `name`; empty: of none. Sent for each
    /// player in the world (the reader itself too) and whenever it changes.
    Tag { player: crate::net::PlayerId, name: String },
    /// Server to client: the capture this player stands in the middle of (§26.293), for its
    /// HUD: what is captured in the player's language, by whom, the seconds left, how many
    /// of its faction are there and how many are needed. Sent as it changes and now and
    /// then; the game counts the seconds down itself. An empty `title`: none any more.
    Capture { title: String, by: String, left: u16, whole: u16, here: u8, need: u8 },
}

/// The longest name of a faction (bytes).
pub const FACTION_NAME_MAX: usize = 24;

pub fn pack_faction(m: &Faction) -> Vec<u8> {
    let mut b = vec![kind::FACTION];
    match m {
        Faction::Open => b.push(0),
        Faction::Tag { player, name } => {
            b.push(1);
            b.extend_from_slice(&player.to_le_bytes());
            let n = cut(name, FACTION_NAME_MAX);
            b.push(n.len() as u8);
            b.extend_from_slice(n.as_bytes());
        }
        Faction::Capture { title, by, left, whole, here, need } => {
            b.push(2);
            put_str16(&mut b, title, WINDOW_SHORT_MAX);
            put_str16(&mut b, by, FACTION_NAME_MAX);
            b.extend_from_slice(&left.to_le_bytes());
            b.extend_from_slice(&whole.to_le_bytes());
            b.extend_from_slice(&[*here, *need]);
        }
    }
    b
}

pub fn unpack_faction(item: &[u8]) -> Option<Faction> {
    let (&k, rest) = item.split_first()?;
    if k != kind::FACTION {
        return None;
    }
    let mut r = Reader(rest);
    let m = match r.u8()? {
        0 => Faction::Open,
        1 => {
            let player = r.u32()?;
            let n = r.u8()? as usize;
            (n <= FACTION_NAME_MAX).then_some(())?;
            Faction::Tag { player, name: String::from_utf8_lossy(r.take(n)?).into_owned() }
        }
        2 => Faction::Capture { title: get_str16(&mut r, WINDOW_SHORT_MAX)?, by: get_str16(&mut r, FACTION_NAME_MAX)?, left: r.u16()?, whole: r.u16()?, here: r.u8()?, need: r.u8()? },
        _ => return None,
    };
    r.0.is_empty().then_some(m)
}

/// [`Effect::Rules`]'s `unlocked`: which locks open for anyone: the doors' that can be
/// picked; the containers' too; the doors' only a key opens.
pub const UNLOCK_DOORS: u8 = 1;
pub const UNLOCK_CONTAINERS: u8 = 2;
pub const UNLOCK_KEY_DOORS: u8 = 4;

/// The longest notice (bytes).
pub const NOTICE_MAX: usize = 200;

/// An online server's words for one player's screen (entering a safe zone, ...).
pub fn pack_notice(text: &str) -> Vec<u8> {
    let t = &text.as_bytes()[..text.len().min(NOTICE_MAX)];
    let mut b = vec![kind::NOTICE, t.len() as u8];
    b.extend_from_slice(t);
    b
}

pub fn unpack_notice(item: &[u8]) -> Option<String> {
    let (&k, rest) = item.split_first()?;
    if k != kind::NOTICE {
        return None;
    }
    let (&n, text) = rest.split_first()?;
    (text.len() == n as usize && text.len() <= NOTICE_MAX).then(|| String::from_utf8_lossy(text).into_owned())
}

/// The actors one [`Effect::Noticed`] names at most.
pub const NOTICED_MAX: usize = u8::MAX as usize;

/// A visible side effect of a host script (§7), played by each guest.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// A sound form, at a reference (0: none) or a place, as the host played it.
    Sound { sound: u32, at_ref: u32, pos: [f32; 3] },
    /// A music type asked for (MUSC FormID), 0: back to the location's.
    Music { music: u32 },
    /// The session's rules the host set in the lobby: whether players can hurt each
    /// other (item 122), and which locks open for anyone (an online server's `--unlock`:
    /// [`UNLOCK_DOORS`], [`UNLOCK_CONTAINERS`], [`UNLOCK_KEY_DOORS`]). Sent when
    /// they change and when a guest's stream starts.
    Rules { friendly_fire: bool, unlocked: u8 },
    /// An online server to one player (online-server.md §26.25): the server's Hardcore
    /// mode, which that player's game plays by whatever its own setting, and whether that
    /// player is in godmode (an admin's). Sent when its stream starts and when either
    /// changes.
    Standing { hardcore: bool, god: bool },
    /// An online server to one player (online-server.md §26.38): how far away the other
    /// players' name tags are seen at most (game units, its `--nametag-range`), whatever
    /// that player's own setting. Sent in an item of its own (a game before it drops an
    /// item with a record it does not know, so only this) when the player's stream starts.
    TagRange { units: u16 },
    /// An online server to one player (online-server.md §26.141): the Action Points an aid
    /// item used from a quick slot costs (`ap`, 0: none), and how long after one healing
    /// item (a Medicine one that restores health or a limb: a Stimpak, a Doctor's Bag) the
    /// next can be used (`cooldown_ms`, 0: at once). Sent in an item of its own, as
    /// [`Effect::TagRange`], when the player's stream starts.
    QuickUse { ap: u16, cooldown_ms: u32 },
    /// An online server to one player (online-server.md §26.145): whether its players talk
    /// to each other by voice, and how far away a voice is heard at most (game units, its
    /// `voice-range`). Sent in an item of its own when the player's stream starts.
    Voice { on: bool, range: u16 },
    /// An online server to one player (online-server.md §26.154): an admin's own modes.
    /// `fly`: 0 when it walks as anyone; otherwise it flies through everything (the
    /// console's ToggleCollision, `nvf_play::player::NoClip`) at that many times its run.
    /// `hidden`: the others do not see it (the server passes its state on to nobody); its
    /// game is only told. Sent in an item of its own when the player's stream starts and
    /// when either changes.
    Admin { fly: u8, hidden: bool },
    /// An online server to one player (online-server.md §26.163): the server's rules of the
    /// settings page follow, `count` of them ([`Effect::Setting`]); the game takes them once
    /// it holds all. Sent when the player's stream starts, in items of their own.
    SettingsFrom { count: u16 },
    /// One of the server's rules (online-server.md §26.163): a settings row's `key` and its
    /// `value` as the INI keeps it, each at most 255 bytes.
    Setting { key: String, value: String },
    /// An online server to one player (online-server.md §26.160): items its game puts on
    /// (weapons, armour), each once it holds it (a script's `p:equip`, an arena's kit).
    Equip { items: Vec<u32> },
    /// An online server to one player (online-server.md §26.252): every actor that knows of
    /// it now, detecting it or having fought it lately: no hit on one is a sneak attack. Its
    /// game measures no actor's detection of its own. The whole list each time (at most
    /// [`NOTICED_MAX`]), when it changes and now and then while the player sneaks, in an item
    /// of its own (a game before it drops it).
    Noticed { by: Vec<u32> },
    /// An online server to one player (online-server.md §26.253): which placed things do not
    /// move in any game on it (`nvf_play::online::still_things::Still`: 0 none, 1 containers,
    /// 2 and items, 3 and moveable statics). Sent in an item of its own when the player's
    /// stream starts.
    Still { kinds: u8 },
    /// A script played animation group `group` (the bytecode's code) on reference `on`
    /// with start flag `flag`. `settled`: what the host's scripts last asked of it before
    /// this guest's stream started, shown as a draw shows it, not played anew.
    Anim { on: u32, group: u16, flag: u8, settled: bool },
    /// A script reset reference `on`'s animation state (`Reset3DState`).
    AnimReset { on: u32 },
    /// A body part of `actor` went on the host (severed, or `exploded`): part `part` of
    /// body part data `data`, GetHitLocation's `location`, hit at `point` going `dir`;
    /// each guest takes it off and throws the same gore (item 176: Jeannie May's head,
    /// KillActor, was whole on the guest).
    Dismember { actor: u32, data: u32, part: u16, location: i32, exploded: bool, point: [f32; 3], dir: [f32; 3] },
    /// A destructible thing came from destruction stage `before` to `after` (their indices)
    /// on the server just now: a player near it sees the stages' explosions and debris; what
    /// it is after that is its [`Value::Damage`] (online-server.md §26.284).
    Broke { reference: u32, before: i8, after: i8 },
    /// The syncing screen's hand-shake (queue item 186): a guest that has just joined or
    /// come back after going down asks (`done` false) once it stands in its place; the
    /// host sends that guest its whole area again and then answers (`done` true) with the
    /// same `serial`, after those changes on the same ordered stream.
    /// `place` and `feet`: where the guest stands, which the host must hold it at before it
    /// answers (online-server.md 26.4); the answer says them back.
    /// The answer closes the snapshot [`Effect::SyncStart`] opened (online-server.md
    /// §26.50): `count`, the changes sent between the two, so the guest knows it holds all
    /// of them (0 in an ask).
    Sync { serial: u32, done: bool, place: Place, feet: [f32; 3], count: u32 },
    /// Host to guest: the snapshot for ask `serial` starts; its changes follow on the same
    /// ordered stream, then [`Effect::Sync`] with `done` closes it.
    SyncStart { serial: u32 },
    /// Host to guest, before the answer `serial`: NPCs the host has near the guest in that
    /// place (in parts; one may be empty).
    Here { serial: u32, npcs: Vec<u32> },
    /// A grass patch the host's fire lit (`nvf_play::grass_fire::LitPatch`): patch
    /// `(x, y)` with its ground at `z`, of fire `fire`, started with object effect `item`
    /// by `by` (0: a player), burning `secs`. Each guest burns the same patch: the host
    /// decides where fires start and spread.
    GrassFire { x: i32, y: i32, z: f32, fire: u32, item: u32, by: u32, secs: f32 },
    /// Guest to host: a burning shot or blast of the guest's own (object effect `item`)
    /// landed at `pos`; the host lights the grass there as for its own.
    GrassLanded { pos: [f32; 3], item: u32 },
    /// Server to its players (online-server.md §26.306): the fuse of mine `reference` burns
    /// from now, `secs` long. Their games tick and blink it; when it goes off is the
    /// server's word (its [`Value::Enabled`], its blast).
    MineLit { reference: u32, secs: f32 },
    /// Player to server (§26.306): a mine or a charge the player threw (PROJ `proj`) came to
    /// rest at `pos`, facing `heading`. The server checks it and puts the one mine of the
    /// world there, which comes back as any reference it made ([`Value::Exists`]).
    MineLaid { proj: u32, pos: [f32; 3], heading: f32 },
    /// Player to server (§26.306): its detonator was pressed: its charges at rest go off.
    Detonate,
    /// Player to server (§26.306): a hand on a mine or on a rigged trap. `button`: -1 for
    /// the activation itself, otherwise the button pressed in the box the server's
    /// [`Effect::RigSays`] put up.
    RigTouched { reference: u32, button: i8 },
    /// Server to one player (§26.306): what the trap's script says to it: message `message`
    /// of the plugins with its numbers, shown by the player's own game. An answer to a box
    /// with buttons goes back as [`Effect::RigTouched`].
    RigSays { reference: u32, message: u32, numbers: Vec<f32> },
    /// Player to server (§26.306): a shot or a blast of the player's own reached gas cloud
    /// `reference`, by `weapon`; `spark`: a gun fired inside it, or a blast.
    GasHit { reference: u32, weapon: u32, spark: bool },
    /// Server to one player (§26.306): a trap (or another script of the server's world)
    /// hurt a limb of it: its condition `av` (an actor value) down by `amount`, taken from
    /// its stand-in already. Health goes as a hit's effect does (§26.73).
    Harmed { by: u32, av: u8, amount: f32 },
}

/// The numbers one [`Effect::RigSays`] carries at most: a message's own most.
pub const RIG_NUMBERS_MAX: usize = 9;

pub fn pack_effects(effects: &[Effect], max: usize) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut cur = vec![kind::EFFECTS];
    for e in effects {
        let mut rec = Vec::with_capacity(24);
        match e {
            Effect::Sound { sound, at_ref, pos } => {
                rec.push(0);
                rec.extend_from_slice(&sound.to_le_bytes());
                rec.extend_from_slice(&at_ref.to_le_bytes());
                for v in pos {
                    rec.extend_from_slice(&v.to_le_bytes());
                }
            }
            Effect::Music { music } => {
                rec.push(1);
                rec.extend_from_slice(&music.to_le_bytes());
            }
            Effect::Rules { friendly_fire, unlocked } => {
                rec.push(3);
                rec.push(u8::from(*friendly_fire));
                rec.push(*unlocked);
            }
            Effect::Standing { hardcore, god } => {
                rec.push(12);
                rec.push(u8::from(*hardcore));
                rec.push(u8::from(*god));
            }
            Effect::TagRange { units } => {
                rec.push(13);
                rec.extend_from_slice(&units.to_le_bytes());
            }
            Effect::QuickUse { ap, cooldown_ms } => {
                rec.push(15);
                rec.extend_from_slice(&ap.to_le_bytes());
                rec.extend_from_slice(&cooldown_ms.to_le_bytes());
            }
            Effect::Admin { fly, hidden } => {
                rec.push(17);
                rec.push(*fly);
                rec.push(u8::from(*hidden));
            }
            Effect::SettingsFrom { count } => {
                rec.push(19);
                rec.extend_from_slice(&count.to_le_bytes());
            }
            Effect::Setting { key, value } => {
                rec.push(20);
                for t in [key, value] {
                    let t = &t.as_bytes()[..t.len().min(u8::MAX as usize)];
                    rec.push(t.len() as u8);
                    rec.extend_from_slice(t);
                }
            }
            Effect::Equip { items } => {
                rec.push(18);
                let n = items.len().min(u8::MAX as usize);
                rec.push(n as u8);
                for i in &items[..n] {
                    rec.extend_from_slice(&i.to_le_bytes());
                }
            }
            Effect::Noticed { by } => {
                rec.push(21);
                let n = by.len().min(NOTICED_MAX);
                rec.push(n as u8);
                for r in &by[..n] {
                    rec.extend_from_slice(&r.to_le_bytes());
                }
            }
            Effect::Still { kinds } => {
                rec.push(22);
                rec.push(*kinds);
            }
            Effect::Voice { on, range } => {
                rec.push(16);
                rec.push(u8::from(*on));
                rec.extend_from_slice(&range.to_le_bytes());
            }
            Effect::Anim { on, group, flag, settled } => {
                rec.push(4);
                rec.extend_from_slice(&on.to_le_bytes());
                rec.extend_from_slice(&group.to_le_bytes());
                rec.push(*flag);
                rec.push(u8::from(*settled));
            }
            Effect::AnimReset { on } => {
                rec.push(5);
                rec.extend_from_slice(&on.to_le_bytes());
            }
            Effect::Dismember { actor, data, part, location, exploded, point, dir } => {
                rec.push(7);
                rec.extend_from_slice(&actor.to_le_bytes());
                rec.extend_from_slice(&data.to_le_bytes());
                rec.extend_from_slice(&part.to_le_bytes());
                rec.extend_from_slice(&location.to_le_bytes());
                rec.push(u8::from(*exploded));
                for v in point.iter().chain(dir) {
                    rec.extend_from_slice(&v.to_le_bytes());
                }
            }
            Effect::Broke { reference, before, after } => {
                rec.push(23);
                rec.extend_from_slice(&reference.to_le_bytes());
                rec.extend_from_slice(&[*before as u8, *after as u8]);
            }
            Effect::Sync { serial, done, place, feet, count } => {
                rec.push(8);
                rec.extend_from_slice(&serial.to_le_bytes());
                rec.push(u8::from(*done));
                let (kind, form) = match place {
                    Place::Interior(c) => (0u8, *c),
                    Place::Exterior(w) => (1, *w),
                };
                rec.push(kind);
                rec.extend_from_slice(&form.to_le_bytes());
                for v in feet {
                    rec.extend_from_slice(&v.to_le_bytes());
                }
                rec.extend_from_slice(&count.to_le_bytes());
            }
            Effect::SyncStart { serial } => {
                rec.push(14);
                rec.extend_from_slice(&serial.to_le_bytes());
            }
            Effect::Here { serial, npcs } => {
                rec.push(11);
                rec.extend_from_slice(&serial.to_le_bytes());
                rec.extend_from_slice(&(npcs.len() as u16).to_le_bytes());
                for n in npcs {
                    rec.extend_from_slice(&n.to_le_bytes());
                }
            }
            Effect::GrassFire { x, y, z, fire, item, by, secs } => {
                rec.push(9);
                rec.extend_from_slice(&x.to_le_bytes());
                rec.extend_from_slice(&y.to_le_bytes());
                rec.extend_from_slice(&z.to_le_bytes());
                rec.extend_from_slice(&fire.to_le_bytes());
                rec.extend_from_slice(&item.to_le_bytes());
                rec.extend_from_slice(&by.to_le_bytes());
                rec.extend_from_slice(&secs.to_le_bytes());
            }
            Effect::GrassLanded { pos, item } => {
                rec.push(10);
                for v in pos {
                    rec.extend_from_slice(&v.to_le_bytes());
                }
                rec.extend_from_slice(&item.to_le_bytes());
            }
            Effect::MineLit { reference, secs } => {
                rec.push(24);
                rec.extend_from_slice(&reference.to_le_bytes());
                rec.extend_from_slice(&secs.to_le_bytes());
            }
            Effect::MineLaid { proj, pos, heading } => {
                rec.push(25);
                rec.extend_from_slice(&proj.to_le_bytes());
                for v in pos.iter().chain([heading]) {
                    rec.extend_from_slice(&v.to_le_bytes());
                }
            }
            Effect::Detonate => rec.push(26),
            Effect::RigTouched { reference, button } => {
                rec.push(27);
                rec.extend_from_slice(&reference.to_le_bytes());
                rec.push(*button as u8);
            }
            Effect::RigSays { reference, message, numbers } => {
                rec.push(28);
                rec.extend_from_slice(&reference.to_le_bytes());
                rec.extend_from_slice(&message.to_le_bytes());
                let n = numbers.len().min(RIG_NUMBERS_MAX);
                rec.push(n as u8);
                for v in &numbers[..n] {
                    rec.extend_from_slice(&v.to_le_bytes());
                }
            }
            Effect::GasHit { reference, weapon, spark } => {
                rec.push(29);
                rec.extend_from_slice(&reference.to_le_bytes());
                rec.extend_from_slice(&weapon.to_le_bytes());
                rec.push(u8::from(*spark));
            }
            Effect::Harmed { by, av, amount } => {
                rec.push(30);
                rec.extend_from_slice(&by.to_le_bytes());
                rec.push(*av);
                rec.extend_from_slice(&amount.to_le_bytes());
            }
        }
        if cur.len() + rec.len() > max && cur.len() > 1 {
            out.push(std::mem::replace(&mut cur, vec![kind::EFFECTS]));
        }
        cur.extend_from_slice(&rec);
    }
    if cur.len() > 1 {
        out.push(cur);
    }
    out
}

pub fn unpack_effects(item: &[u8]) -> Option<Vec<Effect>> {
    let (&k, rest) = item.split_first()?;
    if k != kind::EFFECTS {
        return None;
    }
    let mut r = Reader(rest);
    let mut out = Vec::new();
    while !r.0.is_empty() {
        out.push(match r.u8()? {
            0 => Effect::Sound { sound: r.u32()?, at_ref: r.u32()?, pos: [r.f32()?, r.f32()?, r.f32()?] },
            1 => Effect::Music { music: r.u32()? },
            // 2 was a script's move of the host's player, which a server has none of
            // (protocol 165): unused.
            3 => Effect::Rules { friendly_fire: r.u8()? != 0, unlocked: r.u8()? },
            12 => Effect::Standing { hardcore: r.u8()? != 0, god: r.u8()? != 0 },
            13 => Effect::TagRange { units: r.u16()? },
            15 => Effect::QuickUse { ap: r.u16()?, cooldown_ms: r.u32()? },
            16 => Effect::Voice { on: r.u8()? != 0, range: r.u16()? },
            17 => Effect::Admin { fly: r.u8()?, hidden: r.u8()? != 0 },
            18 => {
                let n = r.u8()?;
                Effect::Equip { items: (0..n).map(|_| r.u32()).collect::<Option<Vec<u32>>>()? }
            }
            19 => Effect::SettingsFrom { count: r.u16()? },
            20 => {
                let mut t = || -> Option<String> {
                    let n = r.u8()? as usize;
                    Some(String::from_utf8_lossy(r.take(n)?).into_owned())
                };
                let key = t()?;
                Effect::Setting { key, value: t()? }
            }
            21 => {
                let n = r.u8()?;
                Effect::Noticed { by: (0..n).map(|_| r.u32()).collect::<Option<Vec<u32>>>()? }
            }
            22 => Effect::Still { kinds: r.u8()? },
            23 => Effect::Broke { reference: r.u32()?, before: r.u8()? as i8, after: r.u8()? as i8 },
            4 => Effect::Anim { on: r.u32()?, group: r.u16()?, flag: r.u8()?, settled: r.u8()? != 0 },
            5 => Effect::AnimReset { on: r.u32()? },
            // 6: a host's checkpoint, story online's (removed, protocol 144).
            7 => Effect::Dismember {
                actor: r.u32()?,
                data: r.u32()?,
                part: r.u16()?,
                location: r.u32()? as i32,
                exploded: r.u8()? != 0,
                point: [r.f32()?, r.f32()?, r.f32()?],
                dir: [r.f32()?, r.f32()?, r.f32()?],
            },
            8 => {
                let (serial, done) = (r.u32()?, r.u8()? != 0);
                let place = match (r.u8()?, r.u32()?) {
                    (0, c) => Place::Interior(c),
                    (1, w) => Place::Exterior(w),
                    _ => return None,
                };
                Effect::Sync { serial, done, place, feet: [r.f32()?, r.f32()?, r.f32()?], count: r.u32()? }
            }
            14 => Effect::SyncStart { serial: r.u32()? },
            11 => {
                let (serial, n) = (r.u32()?, r.u16()?);
                Effect::Here { serial, npcs: (0..n).map(|_| r.u32()).collect::<Option<Vec<u32>>>()? }
            }
            10 => Effect::GrassLanded { pos: [r.f32()?, r.f32()?, r.f32()?], item: r.u32()? },
            24 => Effect::MineLit { reference: r.u32()?, secs: r.f32()? },
            25 => Effect::MineLaid { proj: r.u32()?, pos: [r.f32()?, r.f32()?, r.f32()?], heading: r.f32()? },
            26 => Effect::Detonate,
            27 => Effect::RigTouched { reference: r.u32()?, button: r.u8()? as i8 },
            28 => {
                let (reference, message, n) = (r.u32()?, r.u32()?, r.u8()?);
                (usize::from(n) <= RIG_NUMBERS_MAX).then_some(())?;
                Effect::RigSays { reference, message, numbers: (0..n).map(|_| r.f32()).collect::<Option<Vec<f32>>>()? }
            }
            29 => Effect::GasHit { reference: r.u32()?, weapon: r.u32()?, spark: r.u8()? != 0 },
            30 => Effect::Harmed { by: r.u32()?, av: r.u8()?, amount: r.f32()? },
            9 => Effect::GrassFire { x: r.u32()? as i32, y: r.u32()? as i32, z: r.f32()?, fire: r.u32()?, item: r.u32()?, by: r.u32()?, secs: r.f32()? },
            _ => return None,
        });
    }
    Some(out)
}

/// What the host knows each guest holds, by reference and component: a change goes
/// only when the value differs from it (§6.3: a reference that changed five times in a
/// tick goes once). The reliable stream delivers every change, so what was sent is what
/// the guest has; when the stream starts again ([`Shadow::clear`]) everything goes again.
#[derive(Default)]
pub struct Shadow {
    held: HashMap<(u32, u8), Value>,
}

impl Shadow {
    /// Whether `value` must go (and note it as sent).
    pub fn take(&mut self, reference: u32, value: &Value) -> bool {
        let key = (reference, value.comp());
        if self.held.get(&key) == Some(value) {
            return false;
        }
        self.held.insert(key, value.clone());
        true
    }

    /// Its component `comp` of `reference`, as sent.
    pub fn value(&self, reference: u32, comp: u8) -> Option<&Value> {
        self.held.get(&(reference, comp))
    }

    /// The guest no longer has `reference` as sent (a digest said otherwise): every
    /// component goes again.
    pub fn forget(&mut self, reference: u32) {
        self.held.retain(|(r, _), _| *r != reference);
    }

    /// What the guest holds of `reference`, as sent.
    pub fn of(&self, reference: u32) -> impl Iterator<Item = &Value> {
        self.held.iter().filter(move |((r, _), _)| *r == reference).map(|(_, v)| v)
    }

    pub fn clear(&mut self) {
        self.held.clear();
    }

    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

// ---- falling bodies (online-server.md §26.305) ---------------------------------------

/// One falling body as the game that simulates it has it now (`net::Msg::Falls`): every
/// other game draws its own ragdoll of it after these.
#[derive(Clone, Debug, PartialEq)]
pub struct Fall {
    /// The NPC, by reference; 0 for a player's own body (the message names the player).
    pub reference: u32,
    /// It lies still: this is where it stays (a player's; an NPC's resting pose is a
    /// [`Value::Pose`]).
    pub rest: bool,
    /// Its ragdoll bodies' bones, as a [`Value::Pose`] has them.
    pub bones: Vec<Option<PoseBone>>,
}

/// A step of a [`Fall`]'s bones' places from its first bone's (a sixteenth of a unit).
const FALL_STEP: f32 = 16.0;

/// A unit quaternion in 32 bits: which of its parts is the largest (left out, made
/// positive), and the three others, 10 bits each of ±1/√2 (about a tenth of a degree).
fn pack_turn(q: [f32; 4]) -> u32 {
    let big = (0..4).max_by(|&a, &b| q[a].abs().total_cmp(&q[b].abs())).unwrap_or(3);
    let sign = if q[big] < 0.0 { -1.0 } else { 1.0 };
    let mut out = big as u32;
    for (i, v) in q.iter().enumerate() {
        if i != big {
            let v = (v * sign * std::f32::consts::SQRT_2).clamp(-1.0, 1.0);
            out = out << 10 | ((v * 511.0).round() + 512.0) as u32;
        }
    }
    out
}

fn unpack_turn(v: u32) -> [f32; 4] {
    let big = (v >> 30) as usize;
    let mut q = [0.0f32; 4];
    let mut at = 20;
    for (i, q) in q.iter_mut().enumerate() {
        if i != big {
            *q = (((v >> at) & 1023) as f32 - 512.0) / 511.0 * std::f32::consts::FRAC_1_SQRT_2;
            at -= 10i32;
        }
    }
    q[big] = (1.0 - q.iter().map(|v| v * v).sum::<f32>()).max(0.0).sqrt();
    q
}

impl Fall {
    /// Its bytes on the wire.
    pub fn wire_len(&self) -> usize {
        let n = self.bones.len().min(MAX_POSE_BONES);
        6 + n.div_ceil(8) + 12 + 10 * self.bones.iter().take(n).flatten().count()
    }

    pub fn write(&self, b: &mut Vec<u8>) {
        let n = self.bones.len().min(MAX_POSE_BONES);
        let bones = &self.bones[..n];
        b.extend_from_slice(&self.reference.to_le_bytes());
        b.extend_from_slice(&[u8::from(self.rest), n as u8]);
        for eight in bones.chunks(8) {
            b.push(eight.iter().enumerate().fold(0, |m, (i, x)| m | u8::from(x.is_some()) << i));
        }
        let from = bones.iter().flatten().next().map_or([0.0; 3], |x| x.at);
        for v in from {
            b.extend_from_slice(&v.to_le_bytes());
        }
        for x in bones.iter().flatten() {
            for (v, f) in x.at.iter().zip(from) {
                b.extend_from_slice(&(((v - f) * FALL_STEP).round().clamp(-32_767.0, 32_767.0) as i16).to_le_bytes());
            }
            b.extend_from_slice(&pack_turn(x.quat()).to_le_bytes());
        }
    }

    pub fn read(r: &mut Reader) -> Option<Fall> {
        let reference = r.u32()?;
        let rest = r.u8()? != 0;
        let n = r.u8()? as usize;
        if n > MAX_POSE_BONES {
            return None;
        }
        let mask = r.take(n.div_ceil(8))?.to_vec();
        let from = [r.f32()?, r.f32()?, r.f32()?];
        if !from.iter().all(|v| v.is_finite() && v.abs() < 1e7) {
            return None;
        }
        let mut bones = Vec::with_capacity(n);
        for i in 0..n {
            if mask[i / 8] >> (i % 8) & 1 == 0 {
                bones.push(None);
                continue;
            }
            let mut at = from;
            for v in &mut at {
                *v += f32::from(r.u16()? as i16) / FALL_STEP;
            }
            bones.push(Some(PoseBone::new(at, unpack_turn(r.u32()?))));
        }
        Some(Fall { reference, rest, bones })
    }
}

// ---- the compact actor stream (§6.3) ------------------------------------------------

/// One moving actor's pose, 18 bytes on the wire (against 41 for `net::NpcState`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActorPose {
    pub reference: u32,
    /// Feet, game units (quantised to a quarter unit, ±2 million units).
    pub feet: [f32; 3],
    /// Heading, radians (quantised to 1/65536 of a turn).
    pub heading: f32,
    /// Aim up or down, radians (to about 0.7 degree).
    pub pitch: f32,
    /// `net::npc_flag` bits.
    pub flags: u8,
    /// Attacks begun (wrapping).
    pub attacks: u8,
    /// Its health in percent (`net::HEALTH_UNKNOWN`: not told), for the bar over its head
    /// on a guest's screen (a guest's copy takes no damage of its own).
    pub health: u8,
}

pub const ACTOR_BYTES: usize = 19;
/// Actor poses per packet (fits the 1200-byte budget with the header).
pub const ACTORS_PER_PACKET: usize = 60;
const QUARTER: f32 = 4.0;
const I24_MAX: i32 = (1 << 23) - 1;

fn put_i24(b: &mut Vec<u8>, v: f32) {
    let q = (v * QUARTER).round().clamp(-(I24_MAX as f32), I24_MAX as f32) as i32;
    b.extend_from_slice(&q.to_le_bytes()[..3]);
}

fn get_i24(r: &mut Reader) -> Option<f32> {
    let b = r.take(3)?;
    let v = i32::from_le_bytes([b[0], b[1], b[2], if b[2] & 0x80 != 0 { 0xFF } else { 0 }]);
    Some(v as f32 / QUARTER)
}

impl ActorPose {
    pub fn write(&self, b: &mut Vec<u8>) {
        b.extend_from_slice(&self.reference.to_le_bytes());
        for v in self.feet {
            put_i24(b, v);
        }
        let turn = self.heading.rem_euclid(std::f32::consts::TAU) / std::f32::consts::TAU;
        b.extend_from_slice(&((turn * 65536.0).round() as u32 as u16).to_le_bytes());
        b.push(((self.pitch / std::f32::consts::FRAC_PI_2).clamp(-1.0, 1.0) * 127.0).round() as i8 as u8);
        b.push(self.flags);
        b.push(self.attacks);
        b.push(self.health);
    }

    pub fn read(r: &mut Reader) -> Option<ActorPose> {
        let reference = r.u32()?;
        let feet = [get_i24(r)?, get_i24(r)?, get_i24(r)?];
        let heading = f32::from(r.u16()?) / 65536.0 * std::f32::consts::TAU;
        let pitch = f32::from(r.u8()? as i8) / 127.0 * std::f32::consts::FRAC_PI_2;
        Some(ActorPose { reference, feet, heading, pitch, flags: r.u8()?, attacks: r.u8()?, health: r.u8()? })
    }

    /// The same pose as the guest will draw it (quantised), to compare with the last sent.
    pub fn quantised(&self) -> ActorPose {
        let mut b = Vec::with_capacity(ACTOR_BYTES);
        self.write(&mut b);
        ActorPose::read(&mut Reader(&b)).expect("own encoding")
    }
}

/// How often an actor's pose goes to a guest (§6.3): at `distance` game units from the
/// guest, `in_view` when it is in front of the guest. Hz.
pub fn pose_hz(distance: f32, in_view: bool) -> f32 {
    // 20 m and 60 m, at 70 units a metre (about 1.43 cm a unit).
    const NEAR: f32 = 20.0 * 70.0;
    const FAR: f32 = 60.0 * 70.0;
    match (distance, in_view) {
        (d, true) if d <= NEAR => 20.0,
        (d, _) if d <= NEAR => 10.0,
        (d, true) if d <= FAR => 10.0,
        _ => 3.0,
    }
}

/// Whether `at` is in front of a player at `eye` looking along `yaw` (compass radians),
/// within a generous 120 degree cone.
pub fn in_view(eye: [f32; 3], yaw: f32, at: [f32; 3]) -> bool {
    let (dx, dy) = (at[0] - eye[0], at[1] - eye[1]);
    let d = dx.hypot(dy);
    if d < 1.0 {
        return true;
    }
    // Compass heading: 0 north (+Y), π/2 east (+X).
    let (fx, fy) = (yaw.sin(), yaw.cos());
    (dx * fx + dy * fy) / d >= (60f32).to_radians().cos()
}

// ---- reading ------------------------------------------------------------------------

/// An online server's own terminals (online-server.md §26.59; the bank's, stage B1): a
/// terminal of the world whose screen the server makes. The player's game draws the
/// server's pages as a terminal's menu and sends back only the row chosen (or an amount
/// typed); every rule and every number is the server's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Term {
    /// Server to client: the references that are the server's terminals (after log-in,
    /// and again when the list changes): activated, they open the server's pages, not
    /// their own menu or hacking.
    Remote { references: Vec<u32> },
    /// Client to server: the player opened `reference`'s screen.
    Open { reference: u32 },
    /// Server to client: a page of `reference`'s screen.
    Page(TermPage),
    /// Client to server: the player chose `row` of page `page` ([`TERM_BACK`]: back, Tab or
    /// Backspace). `serial`: the command's own number (§26.46), heard again it is not made
    /// again.
    Choose { reference: u32, page: u32, row: u16, serial: u32 },
    /// Client to server: the player typed `value` on page `page` (a page with an amount).
    Amount { reference: u32, page: u32, value: u32, serial: u32 },
    /// Client to server: the screen closed.
    Close { reference: u32 },
    /// Server to client: open `reference`'s screen (a banker the player talked to or
    /// `/bank` beside: its pages follow, as a terminal's; §26.105). Its pages' header is
    /// the bank's, its first line the banker's greeting.
    Show { reference: u32 },
    /// Server to client: open container `reference`'s menu (the player's vault at a
    /// banker's bank, §26.105); the stash's own messages follow as for any container.
    OpenContainer { reference: u32 },
    /// Server to client: the server's travel points (§26.212), each its terminal's
    /// reference and its name (after log-in, and again when the list changes): activated,
    /// one opens the World Map on the others.
    Points { points: Vec<(u32, String)> },
    /// Client to server: the player at travel point `from` chose to go to point `to`.
    Travel { from: u32, to: u32 },
    /// Server to client: the base forms of the NPCs the server has lines for that no plugin
    /// holds (§26.276), after log-in and again when they change: a talk with one is the
    /// server's to run, though the player's own data has nothing of the server's for it.
    Talkers { bases: Vec<u32> },
    /// Client to server: the player activated `reference` by hand and it took it (not one
    /// that is locked, nor a talk). The server's scripts hear of those they asked for
    /// (`nvf.world.use`, §26.303); the rest is dropped there.
    Used { reference: u32 },
}

/// A page of a server's terminal ([`Term::Page`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TermPage {
    pub reference: u32,
    /// Its number: a choice names the page it was made on, the server takes it only on the
    /// page it shows now.
    pub page: u32,
    /// Lines centred at the top (the bank's name).
    pub header: Vec<String>,
    /// Lines under them (the balance), as a terminal's welcome text.
    pub body: Vec<String>,
    /// The rows to choose: their line, and whether they can be chosen now.
    pub rows: Vec<(String, bool)>,
    /// The line at the bottom: what the last choice came to.
    pub result: String,
    /// A note shown instead of the rows (a statement), its lines; empty: none.
    pub note: Vec<String>,
    /// An amount to type: the least, the most and the one shown first.
    pub amount: Option<(u32, u32, u32)>,
}

/// [`Term::Choose`]'s row for "back".
pub const TERM_BACK: u16 = u16::MAX;
/// The longest line of a [`TermPage`], bytes (longer is cut at a character's edge).
pub const TERM_LINE: usize = 72;
/// The most lines of each of a [`TermPage`]'s lists.
pub const TERM_LINES: usize = 16;
/// The most references a [`Term::Remote`] names.
pub const TERM_REMOTE: usize = 200;
/// The most travel points a [`Term::Points`] names.
pub const TERM_POINTS: usize = 64;
/// The most NPCs a [`Term::Talkers`] names.
pub const TERM_TALKERS: usize = 200;

pub fn pack_term(m: &Term) -> Vec<u8> {
    let mut b = vec![kind::TERM];
    let u = |b: &mut Vec<u8>, v: u32| b.extend_from_slice(&v.to_le_bytes());
    let line = |b: &mut Vec<u8>, s: &str| {
        let s = cut(s, TERM_LINE);
        b.push(s.len() as u8);
        b.extend_from_slice(s.as_bytes());
    };
    match m {
        Term::Remote { references } => {
            b.push(0);
            let r = &references[..references.len().min(TERM_REMOTE)];
            b.push(r.len() as u8);
            for x in r {
                u(&mut b, *x);
            }
        }
        Term::Open { reference } => {
            b.push(1);
            u(&mut b, *reference);
        }
        Term::Page(p) => {
            b.push(2);
            u(&mut b, p.reference);
            u(&mut b, p.page);
            match p.amount {
                Some((lo, hi, at)) => {
                    b.push(1);
                    u(&mut b, lo);
                    u(&mut b, hi);
                    u(&mut b, at);
                }
                None => b.push(0),
            }
            line(&mut b, &p.result);
            for list in [&p.header, &p.body] {
                let l = &list[..list.len().min(TERM_LINES)];
                b.push(l.len() as u8);
                l.iter().for_each(|s| line(&mut b, s));
            }
            let rows = &p.rows[..p.rows.len().min(TERM_LINES)];
            b.push(rows.len() as u8);
            for (s, on) in rows {
                b.push(u8::from(*on));
                line(&mut b, s);
            }
            // The note last, cut to what the item has room for (`crate::rel::ITEM_MAX`).
            let room = |b: &Vec<u8>, s: &str| b.len() + 2 + cut(s, TERM_LINE).len() <= crate::rel::ITEM_MAX;
            let at = b.len();
            b.push(0);
            let mut n = 0u8;
            for s in p.note.iter().take(TERM_LINES * 2) {
                if !room(&b, s) {
                    break;
                }
                line(&mut b, s);
                n += 1;
            }
            b[at] = n;
        }
        Term::Choose { reference, page, row, serial } => {
            b.push(3);
            u(&mut b, *reference);
            u(&mut b, *page);
            b.extend_from_slice(&row.to_le_bytes());
            u(&mut b, *serial);
        }
        Term::Amount { reference, page, value, serial } => {
            b.push(4);
            u(&mut b, *reference);
            u(&mut b, *page);
            u(&mut b, *value);
            u(&mut b, *serial);
        }
        Term::Close { reference } => {
            b.push(5);
            u(&mut b, *reference);
        }
        Term::Show { reference } => {
            b.push(6);
            u(&mut b, *reference);
        }
        Term::OpenContainer { reference } => {
            b.push(7);
            u(&mut b, *reference);
        }
        Term::Talkers { bases } => {
            b.push(10);
            let l = &bases[..bases.len().min(TERM_TALKERS)];
            b.push(l.len() as u8);
            l.iter().for_each(|x| u(&mut b, *x));
        }
        Term::Points { points } => {
            b.push(8);
            let p = &points[..points.len().min(TERM_POINTS)];
            b.push(p.len() as u8);
            for (r, name) in p {
                u(&mut b, *r);
                line(&mut b, name);
            }
        }
        Term::Travel { from, to } => {
            b.push(9);
            u(&mut b, *from);
            u(&mut b, *to);
        }
        Term::Used { reference } => {
            b.push(11);
            u(&mut b, *reference);
        }
    }
    b
}

pub fn unpack_term(item: &[u8]) -> Option<Term> {
    let (&k, rest) = item.split_first()?;
    if k != kind::TERM {
        return None;
    }
    let mut r = Reader(rest);
    let line = |r: &mut Reader| -> Option<String> {
        let n = r.u8()? as usize;
        (n <= TERM_LINE).then_some(())?;
        Some(String::from_utf8_lossy(r.take(n)?).into_owned())
    };
    let lines = |r: &mut Reader, max: usize| -> Option<Vec<String>> {
        let n = r.u8()? as usize;
        (n <= max).then_some(())?;
        (0..n).map(|_| line(r)).collect()
    };
    let m = match r.u8()? {
        0 => {
            let n = r.u8()? as usize;
            (n <= TERM_REMOTE).then_some(())?;
            Term::Remote { references: (0..n).map(|_| r.u32()).collect::<Option<_>>()? }
        }
        1 => Term::Open { reference: r.u32()? },
        2 => {
            let (reference, page) = (r.u32()?, r.u32()?);
            let amount = match r.u8()? {
                0 => None,
                1 => Some((r.u32()?, r.u32()?, r.u32()?)),
                _ => return None,
            };
            let result = line(&mut r)?;
            let header = lines(&mut r, TERM_LINES)?;
            let body = lines(&mut r, TERM_LINES)?;
            let n = r.u8()? as usize;
            (n <= TERM_LINES).then_some(())?;
            let rows = (0..n).map(|_| line_on(&mut r)).collect::<Option<Vec<_>>>()?;
            let note = lines(&mut r, TERM_LINES * 2)?;
            Term::Page(TermPage { reference, page, header, body, rows, result, note, amount })
        }
        3 => Term::Choose { reference: r.u32()?, page: r.u32()?, row: r.u16()?, serial: r.u32()? },
        4 => Term::Amount { reference: r.u32()?, page: r.u32()?, value: r.u32()?, serial: r.u32()? },
        5 => Term::Close { reference: r.u32()? },
        6 => Term::Show { reference: r.u32()? },
        7 => Term::OpenContainer { reference: r.u32()? },
        8 => {
            let n = r.u8()? as usize;
            (n <= TERM_POINTS).then_some(())?;
            Term::Points { points: (0..n).map(|_| Some((r.u32()?, line(&mut r)?))).collect::<Option<_>>()? }
        }
        9 => Term::Travel { from: r.u32()?, to: r.u32()? },
        10 => {
            let n = r.u8()? as usize;
            (n <= TERM_TALKERS).then_some(())?;
            Term::Talkers { bases: (0..n).map(|_| r.u32()).collect::<Option<_>>()? }
        }
        11 => Term::Used { reference: r.u32()? },
        _ => return None,
    };
    r.0.is_empty().then_some(m)
}

/// A [`TermPage`] row: whether it can be chosen, and its line.
fn line_on(r: &mut Reader) -> Option<(String, bool)> {
    let on = match r.u8()? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let n = r.u8()? as usize;
    (n <= TERM_LINE).then_some(())?;
    Some((String::from_utf8_lossy(r.take(n)?).into_owned(), on))
}

pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    pub fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    pub fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn f32(&mut self) -> Option<f32> {
        self.u32().map(f32::from_bits)
    }
}

pub fn fnv1a(b: &[u8]) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for &x in b {
        h ^= u32::from(x);
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A falling body's bones come back within a sixteenth of a unit and a fifth of a degree.
    #[test]
    fn a_falls_bones_round_trip_closely() {
        let turns = [[0.5, 0.5, 0.5, 0.5], [-0.1, 0.7, -0.7, 0.1], [0.0, 0.0, -1.0, 0.0], [0.6, 0.0, 0.0, -0.8], [0.18, -0.36, 0.55, 0.73]];
        let bones: Vec<Option<PoseBone>> = turns
            .iter()
            .enumerate()
            .map(|(i, q)| {
                let n = q.iter().map(|v| v * v).sum::<f32>().sqrt();
                (i != 2).then(|| PoseBone::new([-70_000.3 + i as f32 * 11.7, 5_000.1 - i as f32 * 3.3, 8_123.4], q.map(|v| v / n)))
            })
            .collect();
        let fall = Fall { reference: 0x0010_4C3A, rest: true, bones };
        let mut b = Vec::new();
        fall.write(&mut b);
        assert_eq!(b.len(), fall.wire_len());
        let back = Fall::read(&mut Reader(&b)).unwrap();
        assert_eq!((back.reference, back.rest, back.bones.len()), (fall.reference, true, 5));
        for (x, y) in fall.bones.iter().zip(&back.bones) {
            let (Some(x), Some(y)) = (x, y) else {
                assert!(x.is_none() && y.is_none());
                continue;
            };
            assert!(x.at.iter().zip(y.at).all(|(a, b)| (a - b).abs() < 0.07), "{x:?} {y:?}");
            let dot: f32 = x.quat().iter().zip(y.quat()).map(|(a, b)| a * b).sum();
            assert!(2.0 * dot.abs().min(1.0).acos() < 0.2f32.to_radians() + 1e-3, "{x:?} {y:?}");
        }
        // Cut short, or a mask of more bones than there are bytes for.
        assert!(Fall::read(&mut Reader(&b[..b.len() - 1])).is_none());
    }

    /// A script's windows read back as they went; a cut one does not parse.
    #[test]
    fn windows_round_trip() {
        let v = WindowView { id: "daily".into(), title: "Награда".into(), text: "Take it".into(), list: vec!["a".into(), "b".into()], buttons: vec![("ok".into(), "OK".into())], input: Some("name".into()), ..Default::default() };
        let map = WindowMap { world: 0x000D_A726, marks: vec![WindowMark { name: "Dam".into(), notes: vec!["Held by Khans".into(), "since today".into()], at: [74_712, -24_848], tone: MarkTone::Other }, WindowMark { tone: MarkTone::Own, ..Default::default() }] };
        let paged = WindowView { id: "faction".into(), tabs: vec![("t-main".into(), "Faction".into()), ("t-map".into(), "Map".into())], tab: 1, map: Some(map), ..Default::default() };
        for m in [Window::Show(v), Window::Show(paged), Window::Show(WindowView::default()), Window::Close { id: "daily".into() }, Window::Press { id: "daily".into(), button: "ok".into(), selected: Some(1), input: Some("x".into()) }, Window::Press { id: "w".into(), button: "b".into(), selected: None, input: None }] {
            let b = pack_window(&m);
            assert_eq!(unpack_window(&b), Some(m));
            assert_eq!(unpack_window(&b[..b.len() - 1]), None);
        }
    }

    /// A window longer than an item goes in parts, each within an item, and is whole again at
    /// the other end: a job board's ten lines in Russian, and the longest window there is.
    #[test]
    fn a_long_window_goes_in_parts() {
        let board = WindowView { id: "jobs".into(), title: "Доска заданий".into(), text: "Выбери задание.".into(), list: vec!["Шкуры золотых гекко: принести 5 x Golden Gecko Hide. Награда: 250 крышек".into(); 10], buttons: vec![("take".into(), "Взять".into())], ..Default::default() };
        let longest = WindowView { id: "w".repeat(WINDOW_SHORT_MAX), title: "t".repeat(WINDOW_SHORT_MAX), text: "x".repeat(WINDOW_TEXT_MAX), list: vec!["l".repeat(WINDOW_SHORT_MAX); WINDOW_LINES_MAX], buttons: vec![("b".repeat(WINDOW_SHORT_MAX), "c".repeat(WINDOW_SHORT_MAX)); WINDOW_BUTTONS_MAX], input: Some("i".repeat(WINDOW_SHORT_MAX)), tabs: vec![("t".repeat(WINDOW_SHORT_MAX), "u".repeat(WINDOW_SHORT_MAX)); WINDOW_TABS_MAX], tab: 0, map: Some(WindowMap { world: 1, marks: vec![WindowMark { name: "m".repeat(WINDOW_SHORT_MAX), notes: vec!["n".repeat(WINDOW_SHORT_MAX); 2], ..Default::default() }; WINDOW_MARKS_MAX] }) };
        for v in [board, longest] {
            let m = Window::Show(v);
            let items = pack_window_items(&m);
            assert!(items.len() > 1);
            let mut parts = WindowParts::default();
            let (last, first) = items.split_last().unwrap();
            for i in first {
                assert!(i.len() <= crate::rel::ITEM_MAX && unpack_window(i).is_none());
                assert_eq!(parts.take(i), Some(None));
            }
            assert_eq!(parts.take(last), Some(Some(m)));
        }
        let short = Window::Close { id: "jobs".into() };
        assert_eq!(pack_window_items(&short), vec![pack_window(&short)]);
        assert_eq!(WindowParts::default().take(&pack_window(&short)), None);
    }

    /// The server's quests for the Pip-Boy read back as they went, in parts when long; a cut
    /// one does not parse; a journal past a window's whole keeps the quests that fit.
    #[test]
    fn a_journal_round_trips_and_keeps_what_fits() {
        let mark = JournalMark { space: 0x000D_A726, indoors: false, pos: [-68000.5, 3000.0, 8400.25], reference: 0x0010_4E84 };
        let q = |id: &str, state| JournalEntry { id: id.into(), name: "Шкуры гекко".into(), text: "Санни Смайлс просит шкуры.".into(), state, objectives: vec![("Принести 10 x Gecko Hide (3 из 10)".into(), false), ("Вернуться за наградой".into(), true)], marks: vec![mark, JournalMark { indoors: true, reference: 0, ..mark }] };
        for m in [Window::Journal(vec![]), Window::Journal(vec![q("gecko_hides", JournalState::Running), q("coyote_hunt", JournalState::Completed), q("f", JournalState::Failed)])] {
            let b = pack_window(&m);
            assert_eq!(unpack_window(&b), Some(m.clone()));
            assert_eq!(unpack_window(&b[..b.len() - 1]), None);
            let mut parts = WindowParts::default();
            let items = pack_window_items(&m);
            let got = items.iter().fold(None, |_, i| parts.take(i).unwrap_or_else(|| unpack_window(i)));
            assert_eq!(got, Some(m));
        }
        let big = JournalEntry { id: "i".repeat(WINDOW_SHORT_MAX), name: "n".repeat(WINDOW_SHORT_MAX), text: "t".repeat(JOURNAL_TEXT_MAX), state: JournalState::Running, objectives: vec![("o".repeat(WINDOW_SHORT_MAX), false); JOURNAL_OBJECTIVES_MAX], marks: vec![mark; JOURNAL_MARKS_MAX] };
        let m = Window::Journal(vec![big; JOURNAL_QUESTS_MAX]);
        let whole = pack_window(&m);
        assert!(whole.len() <= WINDOW_WHOLE_MAX);
        let Some(Window::Journal(kept)) = unpack_window(&whole) else { panic!("no journal") };
        assert!(!kept.is_empty() && kept.len() < JOURNAL_QUESTS_MAX, "{}", kept.len());
        let mut parts = WindowParts::default();
        let items = pack_window_items(&m);
        let (last, first) = items.split_last().unwrap();
        for i in first {
            assert_eq!(parts.take(i), Some(None));
        }
        assert_eq!(parts.take(last), Some(Some(Window::Journal(kept))));
    }

    /// A server terminal's messages read back as they went; a cut one does not parse; a page
    /// whose note would not fit one item is cut to fit.
    #[test]
    fn term_round_trips_and_a_page_fits_an_item() {
        let page = TermPage {
            reference: 0xFF00_0100,
            page: 7,
            header: vec!["Mojave Credit Union".into()],
            body: vec!["Balance: 1350 caps".into(), "Caps held: 20".into()],
            rows: vec![("Deposit...".into(), true), ("Withdraw...".into(), false)],
            result: "Deposited 100.".into(),
            note: vec!["+100 deposit".into()],
            amount: Some((1, 500, 100)),
        };
        for m in [
            Term::Remote { references: vec![0x0012_3456, 0xFF00_0100] },
            Term::Open { reference: 0x0012_3456 },
            Term::Page(page.clone()),
            Term::Page(TermPage::default()),
            Term::Choose { reference: 1, page: 7, row: TERM_BACK, serial: 9 },
            Term::Amount { reference: 1, page: 7, value: 250, serial: 10 },
            Term::Close { reference: 1 },
            Term::Show { reference: 2 },
            Term::OpenContainer { reference: 3 },
            Term::Points { points: vec![(0x0100_080F, "Primm".into()), (0x0100_0826, "Good Springs".into())] },
            Term::Points { points: Vec::new() },
            Term::Talkers { bases: vec![0x0010_4E84, 0x0100_1003] },
            Term::Talkers { bases: Vec::new() },
            Term::Travel { from: 0x0100_080F, to: 0x0100_0826 },
            Term::Used { reference: 0x0010_4C0F },
        ] {
            let b = pack_term(&m);
            assert_eq!(unpack_term(&b), Some(m), "{b:?}");
            assert_eq!(unpack_term(&b[..b.len() - 1]), None);
        }
        assert_eq!(unpack_term(&pack_chat(&Chat::Say { channel: 0, text: "hi".into() })), None);
        let long = TermPage { note: vec!["ж".repeat(100); 40], ..page };
        let b = pack_term(&Term::Page(long));
        assert!(b.len() <= crate::rel::ITEM_MAX, "{}", b.len());
        let Some(Term::Page(p)) = unpack_term(&b) else { panic!() };
        assert!(!p.note.is_empty() && p.note.len() < 40 && p.note[0].len() == TERM_LINE, "cut to fit, each line at a character's edge");
        assert_eq!(lane_of(&b, true), crate::rel::Lane::Ops);
    }

    /// A game master's messages read back as they went; a cut one does not parse.
    #[test]
    fn gm_round_trips() {
        for m in [Gm::Role { admin: true }, Gm::Role { admin: false }, Gm::Spawn { form: 0x0001_5169, count: 25 }] {
            let b = pack_gm(&m);
            assert_eq!(unpack_gm(&b), Some(m));
            assert_eq!(unpack_gm(&b[..b.len() - 1]), None);
        }
        assert_eq!(unpack_gm(&pack_chat(&Chat::Say { channel: 0, text: "hi".into() })), None);
    }

    /// A house's messages go there and back; one cut short, or of another kind, is none.
    #[test]
    fn house_messages_round_trip() {
        let card = HouseCard { id: 2, doors: vec![0x0012_5BB1], title: "Abandoned Shack".into(), price: 5000, upkeep: 250, days: 7, owner: "Боб".into(), role: HOUSE_OWNER, left: -3 };
        for m in [House::Doors { doors: vec![0x0010_5E7A, 0xFF00_0001] }, House::Doors { doors: Vec::new() }, House::Card(card.clone()), House::Card(HouseCard { owner: String::new(), role: HOUSE_STRANGER, left: 0, ..card }), House::Buy { id: 2 }, House::Catalog { first: 16, total: 18, step: 15, items: vec![BuildItem { base: 0x0009_874E, price: 300, name: "Footlocker".into(), category: "Storage".into() }, BuildItem { base: 0x0001_5838, price: 500, name: "Bed".into(), category: "Furniture > Beds".into() }] }, House::Place { item: 3, pos: [10.5, -200.0, 64.25], yaw: 1.5 }, House::Remove { reference: 0xFF00_0123 }, House::Mine { cells: vec![0x0012_5BB2, 0x0015_5951] }, House::Mine { cells: Vec::new() }] {
            let b = pack_house(&m);
            assert_eq!(unpack_house(&b), Some(m));
            assert_eq!(unpack_house(&b[..b.len() - 1]), None);
        }
        assert_eq!(unpack_house(&pack_party(&Party::Leave)), None);
        assert_eq!(lane_of(&pack_house(&House::Doors { doors: vec![1] }), true), crate::rel::Lane::Ops);
    }

    /// A faction's messages go there and back; one cut short, or of another kind, is none.
    #[test]
    fn faction_messages_round_trip() {
        for m in [Faction::Open, Faction::Capture { title: "Захват: Hoover Dam".into(), by: "Khans".into(), left: 754, whole: 900, here: 5, need: 5 }, Faction::Capture { title: String::new(), by: String::new(), left: 0, whole: 0, here: 0, need: 0 }, Faction::Tag { player: 70_002, name: "Desert Rangers".into() }, Faction::Tag { player: 70_002, name: String::new() }] {
            let b = pack_faction(&m);
            assert_eq!(unpack_faction(&b), Some(m));
            assert_eq!(unpack_faction(&b[..b.len() - 1]), None);
        }
        assert_eq!(unpack_faction(&pack_party(&Party::Leave)), None);
        let long = pack_faction(&Faction::Tag { player: 1, name: "x".repeat(60) });
        assert_eq!(unpack_faction(&long), Some(Faction::Tag { player: 1, name: "x".repeat(FACTION_NAME_MAX) }));
        assert_eq!(lane_of(&pack_faction(&Faction::Open), false), crate::rel::Lane::Ops);
    }

    /// A party's messages go there and back; one cut short, or of another kind, is none.
    #[test]
    fn party_messages_round_trip() {
        let place = PartyPlace { player: 70_002, place: Place::Interior(0x0010_5E7A), feet: [1.5, -2.0, 300.25], yaw: 1.25, health: 80 };
        for m in [
            Party::Invite { player: 70_001 },
            Party::Answer { yes: true },
            Party::Leave,
            Party::Kick { player: 70_003 },
            Party::Ping { from: 0, blob: vec![1, 2, 3] },
            Party::State { leader: 70_001, members: vec![(70_001, "Ann".into()), (70_002, "Боб".into())] },
            Party::State { leader: 0, members: Vec::new() },
            Party::Invited { by: 70_001, name: "Ann".into() },
            Party::Places { places: vec![place, PartyPlace { place: Place::Exterior(0x000D_A726), ..place }] },
        ] {
            let b = pack_party(&m);
            assert_eq!(unpack_party(&b), Some(m));
            assert_eq!(unpack_party(&b[..b.len() - 1]), None);
        }
        assert_eq!(unpack_party(&pack_gm(&Gm::Role { admin: true })), None);
        assert_eq!(lane_of(&pack_party(&Party::Leave), false), crate::rel::Lane::Ops);
    }

    #[test]
    fn chat_lines_round_trip_and_are_cut_at_a_character() {
        for m in [Chat::Say { channel: chat_channel::NEAR, text: "привет".into() }, Chat::Line { channel: chat_channel::GLOBAL, from: "Courier".into(), text: "hello".into() }] {
            let b = pack_chat(&m);
            assert_eq!(unpack_chat(&b), Some(m));
            assert_eq!(unpack_chat(&b[..b.len() - 1]), None);
        }
        let long = "ж".repeat(150);
        let Some(Chat::Say { text, .. }) = unpack_chat(&pack_chat(&Chat::Say { channel: 0, text: long })) else { panic!() };
        assert_eq!(text.chars().count(), CHAT_MAX / 2);
    }

    fn every_kind() -> Vec<Change> {
        vec![
            Change { reference: 0x10A202, value: Value::Enabled { enabled: true, deleted: false } },
            Change { reference: 0x5, value: Value::Place { cell: 0x1234, pos: [1.5, -2.0, 300.25], rot: [0.0, 0.1, 3.0], scale: 0.0 } },
            Change { reference: 0x6, value: Value::Open(true) },
            Change { reference: 0x7, value: Value::Lock { has: true, locked: false, level: 50 } },
            Change { reference: 0x8, value: Value::Life { dead: true, level: 12 } },
            Change { reference: 0x9, value: Value::Look { base: 0x1F, level: 12, all_levels: true, rolls: 2, worn: vec![0x10, 0x11, 0x12] } },
            Change { reference: 0xFF00_0001, value: Value::Exists { base: 0x22, cell: 0x33, pos: [1.0; 3], rot: [0.5; 3] } },
            Change { reference: 0xA, value: Value::Anim { furniture: 0x44, weapon: 0x55, hostile: true, space: 0x0010_4C00 } },
            Change { reference: 0xFF00_0002, value: Value::Item { base: 0x15169, count: 3, cell: 0x33, pos: [1.0, 2.0, 3.0], rot: [0.0, 0.0, 1.5], mods: 0, condition: None } },
            Change { reference: 0xFF00_0003, value: Value::Item { base: 0x7EA24, count: 1, cell: 0x33, pos: [1.0, 2.0, 3.0], rot: [0.0; 3], mods: 7, condition: Some(0.5) } },
            Change { reference: 0xFF00_0003, value: Value::Pose { bones: vec![Some(PoseBone::new([10.0, -20.5, 300.0], [0.0, 0.0, 0.70710677, 0.70710677])), None, Some(PoseBone { at: [1.0, 2.0, 3.0], turn: [-32767, 0, 0, 1] })] } },
            Change { reference: 0xB, value: Value::Limbs { gone: vec![(1, true), (13, false)] } },
            Change { reference: 0xB, value: Value::Limbs { gone: Vec::new() } },
            Change { reference: 0xC, value: Value::Damage(Some(Damage { stages: 3, destroyed: true, burning: false })) },
            Change { reference: 0xC, value: Value::Damage(Some(Damage { stages: 0, destroyed: false, burning: true })) },
            Change { reference: 0xC, value: Value::Damage(None) },
            Change { reference: 0xD, value: Value::Ash { culled: true, pile: 0xFF00_0004 } },
            Change { reference: 0xD, value: Value::Ash { culled: false, pile: 0 } },
        ]
    }

    #[test]
    fn a_pose_bone_keeps_its_turn() {
        let q = [0.1f32, -0.2, 0.3, 0.9];
        let n = q.iter().map(|v| v * v).sum::<f32>().sqrt();
        let unit = q.map(|v| v / n);
        let back = PoseBone::new([0.0; 3], unit).quat();
        assert!(back.iter().zip(&unit).all(|(a, b)| (a - b).abs() < 1e-4), "{back:?}");
    }

    #[test]
    fn every_stash_message_round_trips_and_a_view_goes_in_pages() {
        let all = [
            Stash::Open { container: 0x0010_4C40 },
            Stash::Close { container: 0x0010_4C40 },
            Stash::Take { serial: 9, container: 0x0010_4C40, item: 0x0F, count: 25 },
            Stash::Units { container: 0x0010_4C40, serial: 9, units: vec![(0x0002_9F21, 1, 4200, 3), (0x0001_5169, 2, -1, 0)] },
            Stash::Put { serial: u32::MAX, container: 0xFF00_0042, item: 0x0001_5169, count: 1 },
            Stash::View { container: 0x0010_4C40, serial: 7, page: 1, pages: 2, items: vec![(0x0F, 120), (0x0001_5169, -1)] },
            Stash::Glance { container: 0x0010_4C41, serial: 8, page: 0, pages: 1, items: vec![(0x0F, 3)] },
            Stash::Refused { container: 0x0010_4C40, item: 0x0F, count: 25, put: true, gone: false },
            Stash::Refused { container: 0x0010_4C40, item: 0x0F, count: 1, put: false, gone: true },
            Stash::Seen { container: 0x0010_4C40, serial: 7, upto: 41 },
        ];
        for m in all {
            let b = pack_stash(&m);
            assert_eq!(unpack_stash(&b), Some(m));
            assert_eq!(unpack_stash(&b[..b.len() - 1]), None);
            assert!(unpack_loose(&b).is_none() && unpack_carry(&b).is_none());
        }
        for m in [
            Trade::Barter { serial: 4, merchant: 0x0010_4C0F, stock: 0x0010_4C40, sell: vec![(0x0001_5169, 2)], buy: vec![(0x0F, 3), (0x0002_9F21, 1)], paid: -120 },
            Trade::Craft { serial: 5, recipe: 0x0015_A0B1, times: 2, uses: vec![(0x0001_5169, 1)], makes: vec![(0x0002_9F21, 1)] },
            Trade::Done { serial: 4 },
            Trade::Units { serial: 4, sold: vec![(0x0001_5169, 2, -1, 0), (0x0002_9F21, 1, 4200, 3)], bought: vec![] },
            Trade::Refused { serial: 5, why: "out of reach".into() },
            Trade::Open { merchant: 0x0010_4C0F, stock: 0x0010_4C40 },
            Trade::Prices { merchant: 0x0010_4C0F, stock: 0x0010_4C40, buy: 1.3, sell: 0.7 },
            Trade::Restocked { stock: 0x0010_4C40 },
        ] {
            let b = pack_trade(&m);
            assert_eq!(unpack_trade(&b), Some(m));
            assert_eq!(unpack_trade(&b[..b.len() - 1]), None);
            assert!(unpack_stash(&b).is_none());
        }
        let items: Vec<(u32, i32)> = (0..200).map(|i| (i, 1)).collect();
        let pages = stash_pages(9, 3, &items);
        assert_eq!(pages.len(), 3);
        let mut back = Vec::new();
        for p in &pages {
            let Some(Stash::View { pages: n, items, .. }) = unpack_stash(&pack_stash(p)) else { panic!() };
            assert_eq!(n, 3);
            back.extend(items);
        }
        assert_eq!(back, items);
        assert!(pack_stash(&pages[0]).len() < 1100, "a page fits a reliable frame");
        assert_eq!(stash_pages(9, 4, &[]).len(), 1);
    }

    #[test]
    fn a_notice_round_trips_and_a_long_one_is_cut() {
        let b = pack_notice("Safe zone: Goodsprings");
        assert_eq!(unpack_notice(&b).as_deref(), Some("Safe zone: Goodsprings"));
        assert_eq!(unpack_notice(&b[..b.len() - 1]), None);
        assert_eq!(unpack_notice(&pack_notice(&"x".repeat(500))).map(|t| t.len()), Some(NOTICE_MAX));
        assert!(unpack_account(&b).is_none());
    }

    #[test]
    fn every_account_message_round_trips() {
        let all = [
            Account::Register { name: "Cass".into(), password: "whiskey-sour".into(), lang: "en".into() },
            Account::LogIn { name: "cass".into(), password: "whiskey-sour".into(), lang: "ru".into() },
            Account::Answer { name: "Cass".into(), why: String::new() },
            Account::Answer { name: String::new(), why: "wrong name or password".into() },
            Account::SheetPart { serial: 3, index: 1, total: 2, bytes: vec![1, 2, 3] },
            Account::PluginsPart { serial: 4, index: 0, total: 1, bytes: vec![9, 8] },
            Account::SheetAnswer { why: String::new() },
            Account::SheetAnswer { why: "the attributes add up to 70, not 40".into() },
            Account::ManifestPart { serial: 5, index: 2, total: 3, bytes: vec![7; 900] },
            Account::FileAsk { file: 12, offset: 300 << 20 },
            Account::FileChunk { file: 12, offset: 5 << 30, bytes: vec![0xAB; FILE_CHUNK] },
            Account::FileChunk { file: 0, offset: 0, bytes: Vec::new() },
        ];
        for m in all {
            assert!(pack_account(&m).len() <= crate::rel::ITEM_MAX, "fits a reliable item");
            let b = pack_account(&m);
            assert_eq!(unpack_account(&b), Some(m));
            assert_eq!(unpack_account(&b[..b.len() - 1]), None);
            assert!(unpack_life(&b).is_none() && unpack_stash(&b).is_none());
        }
    }

    #[test]
    fn every_life_message_round_trips() {
        let all = [
            Life::Fell { cell: 0x000D_AEBB, pos: [-71608.0, 2048.0, 8377.4], yaw: 1.5 },
            Life::Body { container: 0xFF00_0123, points: vec!["Goodsprings".into(), "Prospector Saloon".into()], wait: 120 },
            Life::Body { container: 0xFF00_0124, points: Vec::new(), wait: 0 },
            Life::Respawn { choice: 1 },
            Life::SpawnAt { world: 0, interior: 0x0010_8F39, pos: [1148.0, -1820.0, 3336.0], yaw: 0.0, kit: vec![(0x0F, 25), (0x0001_5169, 2)] },
        ];
        for m in all {
            let b = pack_life(&m);
            assert_eq!(unpack_life(&b), Some(m));
            assert_eq!(unpack_life(&b[..b.len() - 1]), None);
            assert!(unpack_stash(&b).is_none() && unpack_loose(&b).is_none());
        }
    }

    #[test]
    fn every_loose_message_round_trips() {
        let all = [
            Loose::Dropped { serial: 1, local: 0xFF80_0001, base: 0x15169, count: 3, cell: 0x33, pos: [1.5, -2.0, 300.0], rot: [0.0, 0.1, 3.0], mods: 0, condition: None },
            Loose::Dropped { serial: 2, local: 0xFF80_0002, base: 0x7EA24, count: 1, cell: 0x33, pos: [1.5, -2.0, 300.0], rot: [0.0; 3], mods: 5, condition: Some(0.84) },
            Loose::Made { local: 0xFF80_0001, host: 0xFF00_0042 },
            Loose::Took { serial: 3, reference: 0xFF00_0042 },
            Loose::Refused { reference: 0xFF00_0042, base: 0x15169, count: 3 },
        ];
        for l in all {
            let b = pack_loose(&l);
            assert_eq!(unpack_loose(&b), Some(l));
            assert_eq!(unpack_loose(&b[..b.len() - 1]), None);
            assert!(unpack_carry(&b).is_none() && unpack_changes(&b).is_none());
        }
    }

    /// The commands that carry their own number (protocol 179, §26.46): the number is the
    /// first word after the message's tag, the rest as in 178.
    #[test]
    fn the_numbered_commands_are_these_bytes() {
        let hex = |b: Vec<u8>| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        let k = |kind: u8, words: &str| format!("{kind:02x}{words}");
        assert_eq!(hex(pack_stash(&Stash::Take { serial: 0x0102_0304, container: 0x0010_4C40, item: 0x0F, count: 2 })), k(kind::STASH, "0200000004030201404c10000f00000002000000"));
        assert_eq!(hex(pack_stash(&Stash::Put { serial: 5, container: 7, item: 8, count: 1 })), k(kind::STASH, "0300000005000000070000000800000001000000"));
        assert_eq!(hex(pack_loose(&Loose::Took { serial: 6, reference: 0xFF00_0042 })), k(kind::LOOSE, "0200000006000000420000ff"));
        let d = pack_loose(&Loose::Dropped { serial: 6, local: 0xFF80_0001, base: 0x0F, count: 3, cell: 0, pos: [0.0; 3], rot: [0.0; 3], mods: 0, condition: None });
        assert_eq!(hex(d[..13].to_vec()), k(kind::LOOSE, "0000000006000000010080ff"));
        assert_eq!(d.len(), 1 + 4 * 14);
    }

    #[test]
    fn a_carried_object_reaches_the_host_as_sent() {
        let c = Carry { reference: 0x0010_4C10, pos: [1.5, -2.25, 900.0], rot: [0.1, 0.0, -3.0], done: true };
        assert_eq!(unpack_carry(&pack_carry(&c)), Some(c));
        assert_eq!(unpack_carry(&pack_carry(&c)[..10]), None);
        assert!(unpack_digest(&pack_carry(&c)).is_none());
    }

    #[test]
    fn every_change_round_trips() {
        let all = every_kind();
        let items = pack_changes(&all, 1100);
        assert_eq!(items.len(), 1);
        assert_eq!(unpack_changes(&items[0]).unwrap(), all);
        // Many are cut into items under the budget, nothing lost.
        let many: Vec<Change> = (0..500).flat_map(|_| every_kind()).collect();
        let items = pack_changes(&many, 1100);
        assert!(items.len() > 1 && items.iter().all(|i| i.len() <= 1100));
        let back: Vec<Change> = items.iter().flat_map(|i| unpack_changes(i).unwrap()).collect();
        assert_eq!(back, many);
        // A cut item does not parse.
        assert!(unpack_changes(&items[0][..items[0].len() - 1]).is_none());
    }

    #[test]
    fn a_change_goes_once_until_it_differs() {
        let mut s = Shadow::default();
        let v = Value::Open(true);
        assert!(s.take(1, &v));
        assert!(!s.take(1, &v));
        assert!(s.take(1, &Value::Open(false)));
        assert!(s.take(1, &Value::Enabled { enabled: true, deleted: false }));
        s.forget(1);
        assert!(s.take(1, &Value::Open(false)));
        s.clear();
        assert!(s.is_empty());
    }

    #[test]
    fn a_digest_is_the_same_whatever_the_order() {
        let a = [Value::Open(true), Value::Enabled { enabled: false, deleted: false }];
        let b = [a[1].clone(), a[0].clone()];
        assert_eq!(digest_of(&a), digest_of(&b));
        assert_ne!(digest_of(&a), digest_of(&[Value::Open(true)]));
        let d = Digest { refs: (0..300).map(|i| (i, i * 7)).collect() };
        let items = pack_digest(&d, 1100);
        assert!(items.len() == 3);
        let back: Vec<(u32, u32)> = items.iter().flat_map(|i| unpack_digest(i).unwrap().refs).collect();
        assert_eq!(back, d.refs);
    }

    #[test]
    fn effects_round_trip() {
        let e = vec![
            Effect::Sound { sound: 0x1, at_ref: 0x2, pos: [3.0, 4.0, 5.0] },
            Effect::Music { music: 0x77 },
            Effect::Rules { friendly_fire: true, unlocked: UNLOCK_DOORS },
            Effect::Rules { friendly_fire: false, unlocked: 0 },
            Effect::Standing { hardcore: true, god: false },
            Effect::Standing { hardcore: false, god: true },
            Effect::TagRange { units: 1350 },
            Effect::QuickUse { ap: 15, cooldown_ms: 10_000 },
            Effect::QuickUse { ap: 0, cooldown_ms: 0 },
            Effect::SettingsFrom { count: 2 },
            Effect::Setting { key: "tweak-run-ap-cost".into(), value: "0.5".into() },
            Effect::Setting { key: "sprint".into(), value: String::new() },
            Effect::Voice { on: true, range: 2500 },
            Effect::Voice { on: false, range: 0 },
            Effect::Admin { fly: 5, hidden: true },
            Effect::Admin { fly: 0, hidden: false },
            Effect::Equip { items: vec![0x0000_4336, 0x0002_0423] },
            Effect::Noticed { by: vec![0x0010_4C79, 0xFF00_0001] },
            Effect::Noticed { by: Vec::new() },
            Effect::Still { kinds: 1 },
            Effect::Broke { reference: 0x0010_7A2C, before: -1, after: 2 },
            Effect::Anim { on: 0x0008_D36C, group: 0x10, flag: 1, settled: false },
            Effect::Anim { on: 0xFF00_0001, group: 0x2A, flag: 0, settled: true },
            Effect::AnimReset { on: 0x0010_4C16 },
            Effect::Dismember { actor: 0x0008_D74C, data: 0x0001_3F0B, part: 1, location: 1, exploded: true, point: [26574.0, -33489.0, 7043.0], dir: [0.0, -1.0, 0.0] },
            Effect::Sync { serial: 7, done: false, place: Place::Interior(0x0010_57F1), feet: [-14.0, 599.0, 544.5], count: 0 },
            Effect::SyncStart { serial: 7 },
            Effect::Sync { serial: 7, done: true, place: Place::Exterior(0x000D_A726), feet: [0.0; 3], count: 412 },
            Effect::Here { serial: 7, npcs: vec![0x0010_4C79, 0xFF00_0001] },
            Effect::Here { serial: 8, npcs: Vec::new() },
            Effect::GrassFire { x: -1052, y: 21, z: 8123.5, fire: 3, item: 0x0004_4B30, by: 0, secs: 6.25 },
            Effect::GrassFire { x: 4, y: -9, z: -12.0, fire: 1, item: 0x0004_4B30, by: 0x0010_4C80, secs: 0.0 },
            Effect::GrassLanded { pos: [-67900.5, 1630.0, 8410.25], item: 0x0004_4B30 },
            Effect::MineLit { reference: 0x0010_4C16, secs: 1.25 },
            Effect::MineLaid { proj: 0x0001_2345, pos: [-67900.5, 1630.0, 8410.25], heading: 1.5 },
            Effect::Detonate,
            Effect::RigTouched { reference: 0x0010_4C16, button: -1 },
            Effect::RigTouched { reference: 0x0010_4C16, button: 1 },
            Effect::RigSays { reference: 0x0010_4C16, message: 0x0001_2346, numbers: vec![35.0] },
            Effect::RigSays { reference: 0x0010_4C16, message: 0x0001_2347, numbers: Vec::new() },
            Effect::GasHit { reference: 0x0010_4C16, weapon: 0x0001_2348, spark: true },
            Effect::Harmed { by: 0x0010_4C16, av: 29, amount: 45.0 },
        ];
        let items = pack_effects(&e, 1100);
        assert_eq!(unpack_effects(&items[0]).unwrap(), e);
    }

    #[test]
    fn a_pose_is_18_bytes_and_close_enough() {
        let p = ActorPose { reference: 0x0010_2030, feet: [-123_456.3, 98_765.6, -1_234.9], heading: 5.0, pitch: -0.4, flags: 0x15, attacks: 200, health: 42 };
        let mut b = Vec::new();
        p.write(&mut b);
        assert_eq!(b.len(), ACTOR_BYTES);
        let q = ActorPose::read(&mut Reader(&b)).unwrap();
        assert_eq!(q.reference, p.reference);
        for k in 0..3 {
            assert!((q.feet[k] - p.feet[k]).abs() <= 0.125 + 1e-3, "{k}: {} vs {}", q.feet[k], p.feet[k]);
        }
        assert!((q.heading - p.heading).abs() < 1e-3);
        assert!((q.pitch - p.pitch).abs() < 0.013);
        assert_eq!((q.flags, q.attacks), (p.flags, p.attacks));
        // Quantising twice changes nothing (what is compared with the last sent).
        assert_eq!(q.quantised(), q);
        // The packet budget holds.
        const _: () = assert!(ACTORS_PER_PACKET * ACTOR_BYTES + 16 <= 1200);
    }

    #[test]
    fn near_actors_in_view_go_most_often() {
        assert_eq!(pose_hz(500.0, true), 20.0);
        assert_eq!(pose_hz(500.0, false), 10.0);
        assert_eq!(pose_hz(3000.0, true), 10.0);
        assert_eq!(pose_hz(3000.0, false), 3.0);
        assert_eq!(pose_hz(9000.0, true), 3.0);
        // Facing north (+Y): ahead is in view, behind is not.
        assert!(in_view([0.0; 3], 0.0, [0.0, 100.0, 0.0]));
        assert!(!in_view([0.0; 3], 0.0, [0.0, -100.0, 0.0]));
        assert!(in_view([0.0; 3], std::f32::consts::FRAC_PI_2, [100.0, 10.0, 0.0]));
    }
}
