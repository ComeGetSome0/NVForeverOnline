//! Devices that take the player somewhere a moment after it used them: a vault door's
//! control panel, a hotel's or a vault's lift (docs/design/online-server.md §26.304).
//!
//! **How they work** [observed: FalloutNV.esm, `fnvtool script decompile`]: the script's
//! OnActivate only begins it, and its GameMode ends it.
//! - The panel before Vault 3 (ACTI 0x000F2DF8, SCPT 0x000F2DF5) plays its handle in
//!   OnActivate and sets its own `mode`; GameMode waits for the handle and then has the
//!   linked door activated by the player (`myLink.activate player`). The door itself (SCPT
//!   0x000685E6) only says it opens from elsewhere. Vault 11's and Vault 19's panels (SCPT
//!   0x000EBFF5, 0x0001A4DC) open a gear door in place the same way.
//! - The lifts of Vault 22, Gomorrah and the Lucky 38 (SCPT 0x000F0F08, 0x0010DDBB,
//!   0x0011206A, 0x0014B261) show a list of floors in OnActivate; GameMode reads the button
//!   (`GetButtonPressed`) and moves the player (`player.MoveTo`).
//!
//! **Why an online guest got nowhere.** A replication guest's game runs no world reference's
//! GameMode (`Game::world_logic_off`), and the server's never heard of the use: the handle
//! moved, or the floors were listed, and nothing came after.
//!
//! **What a guest does now** [design]: such a device ([`trip`]) that its player used by hand
//! runs its script in the guest's own game ([`Game::guest_own_refs`]) for [`TRIP_RUN`]
//! seconds, and as long as its list is unanswered. A script whose GameMode also moves a quest
//! on or kills someone (REPCONN's launch panel, SCPT 0x0008CD97; the explosives of Vault 19,
//! 0x0014394E) is the world's story and stays the server's; so does an actor's own script.

use crate::data::Compiled;
use crate::game::{event, Game, InstKey, MessageBox};
use fnv_script::ir::{Arg, RefIndex, Stmt};
use fnv_script::unit::RefSlot;
use fnv_sim::FormId;

const ACTIVATE: u16 = 0x100D;
/// MoveTo and MoveToMarkerWithFade [observed: schemas/script/functions.json].
const MOVES: [u16; 2] = [0x109E, 0x124F];
/// StartQuest, StopQuest, SetStage, CompleteQuest, SetObjectiveCompleted,
/// SetObjectiveDisplayed, KillActor [observed: schemas/script/functions.json].
const STORY: [u16; 7] = [0x1036, 0x1037, 0x1039, 0x1071, 0x11A2, 0x11A3, 0x108B];

/// How long a device's script runs in a guest's game after its player used it, or answered
/// its list, seconds: a panel's handle takes 0.67 s, and Vault 11's waits for its gear door
/// to put the handle back [design].
pub const TRIP_RUN: f32 = 30.0;

/// What a device's GameMode does with the player who used it (module notes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trip {
    /// It moves the player itself (a lift).
    Moves,
    /// It has something activated by the player (a panel and its door).
    Activates,
}

/// What `unit` does with the player from its GameMode, if it is such a device's script.
pub fn trip(unit: &Compiled) -> Option<Trip> {
    let player = |r: RefIndex| matches!(unit.unit.slot(r), Some(RefSlot::Form(f)) if FormId(f) == FormId::PLAYER_REF);
    let (mut found, mut story) = (None, false);
    unit.program.walk_blocks(event::GAME_MODE, &mut |s| {
        let Stmt::Call { call } = s else { return };
        if STORY.contains(&call.opcode) {
            story = true;
        } else if MOVES.contains(&call.opcode) && call.on.is_some_and(player) {
            found = Some(Trip::Moves);
        } else if call.opcode == ACTIVATE && matches!(call.args.first(), Some(Arg::Ref(r)) if player(*r)) {
            found = found.or(Some(Trip::Activates));
        }
    });
    found.filter(|_| !story)
}

impl Game<'_> {
    /// What `r`'s script does with the player who uses it ([`trip`]); not an actor's.
    fn trip_of(&self, r: FormId) -> Option<Trip> {
        let unit = self.ref_script(r).and_then(|s| self.data.script(s)).filter(|u| u.has_block(event::ON_ACTIVATE))?;
        trip(unit).filter(|_| !self.host_runs_script_of(r, event::GAME_MODE))
    }

    /// Whether using `r` takes the player to another place: a lift, or a panel whose door
    /// leads elsewhere.
    pub fn trip_elsewhere(&self, r: FormId) -> bool {
        match self.trip_of(r) {
            Some(Trip::Moves) => true,
            Some(Trip::Activates) => {
                let placed = self.world.placed;
                placed.get(r).and_then(|p| p.linked).and_then(|d| placed.get(d)).is_some_and(|d| d.teleport.is_some())
            }
            None => false,
        }
    }

    /// The player used `r` by hand and its OnActivate ran: in a replication guest's game such
    /// a device's script goes on here (module notes).
    pub(crate) fn note_trip(&mut self, r: FormId) {
        if self.is_remote_client && self.world_logic_off && self.trip_of(r).is_some() {
            tracing::info!("online: this guest used {}: its script runs here for {TRIP_RUN} s", self.data.name(r));
            self.guest_own_refs.insert(r, TRIP_RUN);
        }
    }

    /// Whether the message box `r`'s script showed is still to be answered or read.
    pub(crate) fn box_waits_for(&self, r: FormId) -> bool {
        let me = MessageBox::owner_of(Some(InstKey::Ref { reference: r }), "");
        self.message_box.as_ref().is_some_and(|m| m.owner.as_ref() == Some(&me))
    }

    /// A door the player's own device opened or closed in place, in a guest's game: noted for
    /// the engine to tell the server, which hears only of doors its player used.
    pub(crate) fn note_trip_door(&mut self, door: FormId) {
        if self.is_remote_client && self.guest_service > 0 {
            self.trip_doors.push(door);
        }
    }

    /// The doors [`Game::note_trip_door`] noted since the last call.
    pub fn take_trip_doors(&mut self) -> Vec<FormId> {
        std::mem::take(&mut self.trip_doors)
    }
}
