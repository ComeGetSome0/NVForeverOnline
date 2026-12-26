//! Items that turn into others as they reach the player's inventory: the merchants' boxes of
//! ammunition, cases and primers, the jars of powder, the DLCs' snow globes
//! (docs/design/online-server.md §26.261).
//!
//! **How they work** [observed: FalloutNV.esm and its nine official plugins, `fnvtool script
//! decompile`, 2026-12-26: 41 such items, 39 MISC and 2 WEAP]: the item's own script gives the
//! player a fixed count of an item (`player.AddItem`) and takes the item itself away
//! (`RemoveMe`). A box of rounds (MISC 0x00166653: 100 of AMMO 0x00158311) notes its OnAdd and
//! does both in the next GameMode, so it opens once the menus are closed; a box of cases (MISC
//! 0x00166D4E: 25) does both in OnAdd. None gives a leveled list, a random count or one of
//! several things.
//!
//! **On an online server** the script runs in the player's own game alone. That game notes
//! each item that took itself away ([`Game::take_unpacked`]) and tells the server it is spent;
//! the server gives its copy of the player what the script gives, read off the script
//! ([`contents`]) and not off the player's word.

use crate::data::{Compiled, GameData};
use crate::game::Game;
use fnv_script::ir::{Arg, Call, RefIndex, Stmt};
use fnv_script::unit::RefSlot;
use fnv_sim::FormId;

const ADD_ITEM: u16 = 0x1002;
const REMOVE_ME: u16 = 0x10A5;

/// What one `item` gives the player as its script takes it away (module notes): each item and
/// its count. `None` for any other item, and for one whose script does not say it plainly (a
/// leveled list, a count that is no number, one of several branches) [design: the server gives
/// nothing it would have to guess].
pub fn contents(data: &GameData, item: FormId) -> Option<Vec<(FormId, i32)>> {
    let unit = data.script(data.script_of_base(item)?)?;
    let mut leaves = false;
    unit.program.walk(&mut |s| leaves |= matches!(s, Stmt::Call { call } if call.opcode == REMOVE_ME && call.args.is_empty()));
    if !leaves {
        return None;
    }
    let blocks: Vec<Vec<(FormId, i32)>> = unit.program.blocks.iter().map(|b| given(data, unit, &b.body)).collect::<Option<_>>()?;
    one_of(blocks).filter(|g| !g.is_empty())
}

/// The one of `ways` that gives something, or nothing if none does; `None` with several (which
/// of them ran is not known).
fn one_of(ways: Vec<Vec<(FormId, i32)>>) -> Option<Vec<(FormId, i32)>> {
    let mut giving = ways.into_iter().filter(|w| !w.is_empty());
    let first = giving.next().unwrap_or_default();
    giving.next().is_none().then_some(first)
}

/// What `body` gives the player; `None` when it cannot be told from the script alone.
fn given(data: &GameData, unit: &Compiled, body: &[Stmt]) -> Option<Vec<(FormId, i32)>> {
    let mut out = Vec::new();
    for s in body {
        match s {
            Stmt::Call { call } if call.opcode == ADD_ITEM => out.extend(added(data, unit, call)?),
            Stmt::If { arms, otherwise } => {
                let ways = arms.iter().map(|a| &a.body).chain(otherwise).map(|b| given(data, unit, b)).collect::<Option<_>>()?;
                out.extend(one_of(ways)?);
            }
            // How often it runs is not known.
            Stmt::While { body, .. } | Stmt::ForEach { body, .. } if !given(data, unit, body)?.is_empty() => return None,
            _ => {}
        }
    }
    Some(out)
}

/// What one AddItem call gives the player (nothing when it is another's).
fn added(data: &GameData, unit: &Compiled, call: &Call) -> Option<Option<(FormId, i32)>> {
    let form = |r: RefIndex| match unit.unit.slot(r) {
        Some(RefSlot::Form(f)) => Some(FormId(f)),
        _ => None,
    };
    if form(call.on?)? != FormId::PLAYER_REF {
        return Some(None);
    }
    let item = match call.args.first()? {
        Arg::Ref(r) => form(*r)?,
        _ => return None,
    };
    let count = match *call.args.get(1)? {
        Arg::Int(n) => n,
        Arg::Float(n) if n.fract() == 0.0 => n as i32,
        _ => return None,
    };
    (count > 0 && data.sig(item) != Some(*b"LVLI")).then_some(Some((item, count)))
}

impl Game<'_> {
    /// An item of the player's took itself away (RemoveMe): noted in an online server's
    /// player's game, for the server (module notes).
    pub(crate) fn note_unpacked(&mut self, holder: FormId, item: FormId) {
        if self.is_remote_client && self.online_services && holder == FormId::PLAYER_REF {
            self.unpacked.push(item);
        }
    }

    /// The items that took themselves away since the last call, for the engine to tell the
    /// server.
    pub fn take_unpacked(&mut self) -> Vec<FormId> {
        std::mem::take(&mut self.unpacked)
    }
}
