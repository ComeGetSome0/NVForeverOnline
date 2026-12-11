//! An online server's own terminals (docs/design/online-server.md §26.59, the bank's stage
//! B1): a terminal of the world whose screen the server makes. The server names them
//! ([`RemoteTerminals::refs`]); activated, one opens neither its own menu nor the hacking
//! game: the screen says it connects, asks the server ([`RemoteAsk::Open`]) and shows the
//! server's pages ([`RemotePage`]) as a terminal's menu, with the same font, cursor, keys
//! and sounds (`super::screen::remote_page`). The game sends back only the row chosen (or
//! an amount typed, digits and Backspace, on a page that asks for one); Tab or Backspace
//! ask the server for its page before; Esc leaves. Every rule and every number is the
//! server's: this game decides nothing.
//!
//! The online client (nvforever `online::terminals`) carries [`RemoteTerminals::out`] to the
//! server and the server's pages into [`RemoteTerminals::pages`].
//!
//! Log: `terminal: server's terminal ...`.

use super::screen::NoteWindow;
use super::TerminalInput;
use bevy::prelude::*;
use std::collections::BTreeSet;

/// The row of "back" ([`RemoteAsk::Choose`]).
pub const BACK: u16 = u16::MAX;
/// Seconds without the server's page before the screen says there is no answer, and a
/// choice sent may be made again [design].
pub const NO_ANSWER: f32 = 10.0;
/// The most digits of an amount.
const DIGITS: usize = 9;

/// The online client's side of the server's terminals (module notes).
#[derive(Resource, Default, Debug)]
pub struct RemoteTerminals {
    /// The references whose screens the server makes.
    pub refs: BTreeSet<u32>,
    /// What the screen asks of the server, to send.
    pub out: Vec<RemoteAsk>,
    /// The server's pages heard, for the screen.
    pub pages: Vec<RemotePage>,
    /// Screens the server asked this game to open (a banker's, §26.100), the newest last;
    /// and the references it has opened so (their screen is the server's, whatever they
    /// are).
    pub show: Vec<u32>,
    pub shown: BTreeSet<u32>,
    /// A container whose menu the server asked this game to open (a vault, §26.100).
    pub open_container: Option<u32>,
    /// The last command's own number.
    serial: u32,
}

impl RemoteTerminals {
    fn next(&mut self) -> u32 {
        self.serial = self.serial.wrapping_add(1).max(1);
        self.serial
    }
}

/// What the screen asks of the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteAsk {
    Open(u32),
    Choose { reference: u32, page: u32, row: u16, serial: u32 },
    Amount { reference: u32, page: u32, value: u32, serial: u32 },
    Close(u32),
}

/// A page of the server's (`nvf_net::repl::TermPage`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemotePage {
    pub reference: u32,
    pub page: u32,
    pub header: Vec<String>,
    pub body: Vec<String>,
    pub rows: Vec<(String, bool)>,
    pub result: String,
    pub note: Vec<String>,
    pub amount: Option<(u32, u32, u32)>,
}

/// The screen of a server's terminal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RemoteView {
    /// The server's page shown (`None`: connecting).
    pub page: Option<RemotePage>,
    pub selected: usize,
    /// No row lit until a key or the pointer comes to the list (as a terminal's menu).
    pub hidden: bool,
    /// The note's first line shown.
    pub scroll: usize,
    /// The amount typed.
    pub typed: String,
    /// A choice sent, the server's page not here yet.
    pub waiting: bool,
    /// Seconds waited for the server's page.
    pub waited: f32,
}

/// What an input came to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Did {
    Nothing,
    /// The lit row moved: the focus sound.
    Focus,
    /// A row taken (sent): the pick sound.
    Picked,
    /// Out of the terminal.
    Leave,
}

impl RemoteView {
    pub fn connecting() -> Self {
        RemoteView { hidden: true, ..Default::default() }
    }

    /// The line at the bottom (NVForever's own words while connecting).
    pub fn result(&self) -> String {
        match &self.page {
            None if self.waited >= NO_ANSWER => fnv_util::words::tr("NO ANSWER FROM THE SERVER").into(),
            None => fnv_util::words::tr("CONNECTING...").into(),
            Some(p) if p.amount.is_some() => format!("{} {}", p.result, self.typed).trim().to_string(),
            Some(p) => p.result.clone(),
        }
    }

    /// The server's new page: the lit row stays on a page with the same rows, else goes to
    /// the first; a new note starts at its top.
    pub fn take(&mut self, p: RemotePage) {
        let old = self.page.take();
        let same_rows = old.as_ref().is_some_and(|o| o.rows.iter().map(|r| &r.0).eq(p.rows.iter().map(|r| &r.0)));
        if !same_rows {
            self.selected = 0;
        }
        self.selected = self.selected.min(p.rows.len().saturating_sub(1));
        if old.as_ref().is_none_or(|o| o.note != p.note) {
            self.scroll = 0;
        }
        if old.as_ref().is_none_or(|o| o.amount != p.amount || o.page != p.page) {
            self.typed = p.amount.map(|a| a.2.to_string()).filter(|s| s != "0").unwrap_or_default();
        }
        (self.waiting, self.waited) = (false, 0.0);
        self.page = Some(p);
    }

    /// Apply an input (module notes); what is asked of the server goes to `r`'s queue.
    /// `window`: the note's lines as the screen last drew them.
    pub fn input(&mut self, cmd: TerminalInput, reference: u32, r: &mut RemoteTerminals, window: Option<NoteWindow>) -> Did {
        if cmd == TerminalInput::Exit {
            return Did::Leave;
        }
        let Some(p) = &self.page else {
            // Connecting: only leaving.
            return if cmd == TerminalInput::Back { Did::Leave } else { Did::Nothing };
        };
        let page = p.page;
        let busy = self.waiting && self.waited < NO_ANSWER;
        let note = !p.note.is_empty();
        let (was, hidden_was) = (self.selected, self.hidden);
        match cmd {
            TerminalInput::Back if busy => Did::Nothing,
            TerminalInput::Back => {
                let serial = r.next();
                r.out.push(RemoteAsk::Choose { reference, page, row: BACK, serial });
                self.waiting = true;
                Did::Picked
            }
            TerminalInput::Erase => {
                self.typed.pop();
                Did::Nothing
            }
            TerminalInput::Digit(d) if p.amount.is_some() => {
                if self.typed.len() < DIGITS && d < 10 && !(self.typed.is_empty() && d == 0) {
                    self.typed.push(char::from(b'0' + d));
                }
                Did::Nothing
            }
            TerminalInput::Step(_, dy) if note => {
                let s = (self.scroll as i64 + dy as i64).max(0) as usize;
                self.scroll = window.map_or(s, |w| s.min(w.last_first()));
                Did::Nothing
            }
            TerminalInput::Select if note => match window.and_then(|w| w.next_page()) {
                Some(next) => {
                    self.scroll = next;
                    Did::Focus
                }
                None => Did::Nothing,
            },
            TerminalInput::Step(_, dy) if !p.rows.is_empty() => {
                if !self.hidden {
                    self.selected = (self.selected as i32 + dy).clamp(0, p.rows.len() as i32 - 1) as usize;
                }
                self.hidden = false;
                if self.selected != was || hidden_was { Did::Focus } else { Did::Nothing }
            }
            TerminalInput::Row(row) if row < p.rows.len() => {
                (self.selected, self.hidden) = (row, false);
                if self.selected != was || hidden_was { Did::Focus } else { Did::Nothing }
            }
            TerminalInput::Select | TerminalInput::Aid(super::AidPick::Item(_)) if busy => Did::Nothing,
            TerminalInput::Select if p.amount.is_some() && !self.typed.is_empty() => {
                let Ok(value) = self.typed.parse::<u32>() else { return Did::Nothing };
                let serial = r.next();
                r.out.push(RemoteAsk::Amount { reference, page, value, serial });
                self.waiting = true;
                Did::Picked
            }
            TerminalInput::Select if self.hidden && !p.rows.is_empty() => {
                self.hidden = false;
                Did::Focus
            }
            TerminalInput::Select | TerminalInput::Aid(super::AidPick::Item(_)) => {
                if let TerminalInput::Aid(super::AidPick::Item(n)) = cmd {
                    (self.selected, self.hidden) = (n.min(p.rows.len().saturating_sub(1)), false);
                }
                if !p.rows.get(self.selected).is_some_and(|r| r.1) {
                    return Did::Nothing;
                }
                let serial = r.next();
                r.out.push(RemoteAsk::Choose { reference, page, row: self.selected as u16, serial });
                self.waiting = true;
                Did::Picked
            }
            _ => Did::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(n: u32, rows: &[(&str, bool)]) -> RemotePage {
        RemotePage { reference: 5, page: n, header: vec!["Bank".into()], body: vec!["Balance: 10".into()], rows: rows.iter().map(|(s, on)| (s.to_string(), *on)).collect(), ..Default::default() }
    }

    /// Connecting, a page, a row chosen once (a second Enter while it waits sends nothing),
    /// a row that cannot be chosen sends nothing, back asks the server, Esc leaves.
    #[test]
    fn the_screen_sends_only_rows_and_waits_for_the_server() {
        let mut r = RemoteTerminals::default();
        let mut v = RemoteView::connecting();
        assert_eq!(v.result(), "CONNECTING...");
        assert_eq!(v.input(TerminalInput::Select, 5, &mut r, None), Did::Nothing);
        v.take(page(1, &[("Deposit...", true), ("Withdraw...", false), ("Exit", true)]));
        assert_eq!(v.input(TerminalInput::Step(0, 1), 5, &mut r, None), Did::Focus, "the first key shows the row");
        assert_eq!(v.input(TerminalInput::Step(0, 1), 5, &mut r, None), Did::Focus);
        assert_eq!(v.input(TerminalInput::Select, 5, &mut r, None), Did::Nothing, "Withdraw cannot be chosen");
        assert!(r.out.is_empty());
        v.input(TerminalInput::Row(0), 5, &mut r, None);
        assert_eq!(v.input(TerminalInput::Select, 5, &mut r, None), Did::Picked);
        assert_eq!(v.input(TerminalInput::Select, 5, &mut r, None), Did::Nothing, "waits for the server");
        assert_eq!(r.out, vec![RemoteAsk::Choose { reference: 5, page: 1, row: 0, serial: 1 }]);
        v.take(page(2, &[("10", true), ("All (40)", true)]));
        assert_eq!(v.selected, 0);
        assert_eq!(v.input(TerminalInput::Back, 5, &mut r, None), Did::Picked);
        assert_eq!(r.out.last(), Some(&RemoteAsk::Choose { reference: 5, page: 2, row: BACK, serial: 2 }));
        assert_eq!(v.input(TerminalInput::Exit, 5, &mut r, None), Did::Leave);
    }

    /// A page that asks for an amount: digits typed (no leading zero, at most nine), erased,
    /// and sent with Enter.
    #[test]
    fn an_amount_is_typed_and_sent() {
        let mut r = RemoteTerminals::default();
        let mut v = RemoteView::connecting();
        v.take(RemotePage { amount: Some((1, 500, 0)), result: "Amount (1-500):".into(), ..page(3, &[]) });
        for d in [0, 2, 5, 7] {
            v.input(TerminalInput::Digit(d), 5, &mut r, None);
        }
        v.input(TerminalInput::Erase, 5, &mut r, None);
        assert_eq!(v.result(), "Amount (1-500): 25");
        assert_eq!(v.input(TerminalInput::Select, 5, &mut r, None), Did::Picked);
        assert_eq!(r.out, vec![RemoteAsk::Amount { reference: 5, page: 3, value: 25, serial: 1 }]);
    }
}
