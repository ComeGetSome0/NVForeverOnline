//! Rigged traps on an online server (docs/design/online-server.md §26.306): bear traps,
//! tripwires, pressure plates, rigged shotguns and the like are the server's, and a player's
//! hand on one is asked of it.
//!
//! - **Which.** An activator whose script has an OnActivate and a GameMode block and names
//!   the traps' quest ([`TRAP_QUEST`]), which holds their skill requirements [observed:
//!   `fnvtool script decompile`; docs/spec-notes/traps.md §3]. Known by the script alone, so
//!   a plugin's own trap made the same way is one too [design].
//! - **Why the server.** A trap's OnLoad arms it and its GameMode reads the button of the
//!   box its OnActivate showed. A player's game runs neither for the world's references, so
//!   online no tripwire could be disarmed, and what was sprung or disarmed on one screen
//!   stayed set on the others [observed: the scripts].
//! - **How.** The player's game asks ([`Game::rig_asks`]); the server runs the block with the
//!   player as its subject ([`Game::touch_rig`]) and gathers what it would show
//!   ([`RigSaid`]) instead of showing it; the player's game shows that from its own data
//!   ([`Game::rig_says`]) and the button goes back, which the script's GameMode then reads
//!   ([`Game::answer_rig`]). Experience and items go to that player as from any script run
//!   with it as the subject (`Game::player_changes`).
//! - **Harm.** What a script of the server's world takes off a player's health or limbs
//!   (DamageActorValue: a bear trap's teeth) is noted for that player's game
//!   ([`Game::note_harm`]); before, only the server's stand-in was hurt.

use crate::actor_values::{HEALTH, LIMB_CONDITIONS};
use crate::game::{event, ActMode, Game, InstKey, RunCtx};
use fnv_script::unit::RefSlot;
use fnv_sim::FormId;

/// The quest that holds the traps' skill requirements; every trap's OnLoad sets its stage 1
/// [observed: FalloutNV.esm QUST 0x0002012B, `fnvtool script decompile`].
pub const TRAP_QUEST: FormId = FormId(0x0002_012B);

/// The harms kept for the players' games at most, should nobody take them (a headless run).
const HARMS_MAX: usize = 256;

/// A message a trap's script showed, for the game of the player it is for.
#[derive(Debug, Clone, PartialEq)]
pub struct RigSaid {
    pub message: FormId,
    pub numbers: Vec<f64>,
    /// It asks for a button.
    pub asks: bool,
}

/// A trap's script running for a player of the server: what it says and the button it reads.
#[derive(Debug, Clone, Default)]
pub struct RigRun {
    said: Vec<RigSaid>,
    button: Option<i32>,
}

/// What a script of the server's world took off a player's stand-in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Harm {
    pub player: FormId,
    /// The reference whose script did it (0: none).
    pub by: FormId,
    /// The health, or a limb's condition.
    pub av: u16,
    pub amount: f64,
}

/// The rigs' side of a game: what an online server and a player's game keep of them.
#[derive(Debug, Clone, Default)]
pub struct Rigs {
    /// A trap's script running now for a player (an online server's).
    pub(crate) run: Option<RigRun>,
    /// This player's hands on mines and traps and its answers, for the server: the
    /// reference, and the button (`None`: the activation itself).
    pub asks: Vec<(FormId, Option<i32>)>,
    /// The trap whose box is on this player's screen.
    shown: Option<FormId>,
    /// What the server's scripts took off its players since the last call.
    pub harms: Vec<Harm>,
}

impl RigRun {
    /// `ShowMessage` in the running script (`functions::misc::show_message`).
    pub(crate) fn say(&mut self, message: FormId, numbers: Vec<f64>, asks: bool) {
        self.said.push(RigSaid { message, numbers, asks });
    }

    /// `GetButtonPressed` in the running script: the player's answer once, then -1.
    pub(crate) fn button(&mut self) -> i32 {
        self.button.take().unwrap_or(-1)
    }
}

/// The owner of a trap's box on the player's screen ([`crate::game::MessageBox::owner`]):
/// no script's, so none of this game's takes its button.
fn owner(rig: FormId) -> String {
    format!("online rig {rig}")
}

impl Game<'_> {
    /// Whether `r` is a rigged trap (module notes).
    pub fn is_rigged(&self, r: FormId) -> bool {
        let acti = crate::functions::base_of(self, r).and_then(|b| self.data.sig(b)).is_some_and(|s| &s == b"ACTI");
        acti && self.ref_script(r).and_then(|s| self.data.script(s)).is_some_and(|u| {
            u.has_block(event::ON_ACTIVATE) && u.has_block(event::GAME_MODE) && u.unit.refs.iter().any(|s| matches!(s, RefSlot::Form(f) if *f == TRAP_QUEST.0))
        })
    }

    /// Run `f` as `player`'s hand on a trap, `button` its answer: what the scripts it runs
    /// say. The server's own box, if any, is left as it was.
    fn rig_run(&mut self, player: FormId, button: Option<i32>, f: impl FnOnce(&mut Self)) -> Vec<RigSaid> {
        let shown = self.message_box.take();
        self.rigs.run = Some(RigRun { said: Vec::new(), button });
        self.with_subject(player, f);
        self.message_box = shown;
        self.rigs.run.take().map(|r| r.said).unwrap_or_default()
    }

    /// An online server's: `player`, a stand-in, activates trap `rig`: its OnActivate runs
    /// for that player, and what it says comes back.
    pub fn touch_rig(&mut self, player: FormId, rig: FormId) -> Vec<RigSaid> {
        self.rig_run(player, None, |g| {
            if let Err(e) = g.activate(FormId::PLAYER_REF, rig, ActMode::Hand) {
                tracing::warn!("traps: {player}'s hand on {rig}: {e}");
            }
        })
    }

    /// An online server's: `player` pressed `button` of the box trap `rig` put up for it.
    /// `again`: the box was OnActivate's, so that block runs once more first: the script's
    /// own variables say who may answer, and another player's hand may have changed them, or
    /// the trap gone off, since. No box from it: nothing to answer (`Err`, with what it says
    /// now). Then its GameMode reads the button.
    pub fn answer_rig(&mut self, player: FormId, rig: FormId, button: i32, again: bool) -> Result<Vec<RigSaid>, Vec<RigSaid>> {
        if again {
            let said = self.touch_rig(player, rig);
            if !said.iter().any(|s| s.asks) {
                return Err(said);
            }
        }
        let Some(script) = self.ref_script(rig) else { return Err(Vec::new()) };
        Ok(self.rig_run(player, Some(button), |g| {
            g.run_event(InstKey::Ref { reference: rig }, script, event::GAME_MODE, None, RunCtx { self_ref: Some(rig), ..Default::default() });
        }))
    }

    /// A player's game: the server's word of what trap `rig` says to this player.
    pub fn rig_says(&mut self, rig: FormId, message: FormId, numbers: &[f64]) -> Result<(), String> {
        let asks = self.data.messages.get(&message).is_some_and(|m| !m.buttons.is_empty());
        crate::functions::misc::put_message(self, message, numbers, Some(rig), owner(rig))?;
        if asks {
            self.rigs.shown = Some(rig);
        }
        Ok(())
    }

    /// A player's game: what it asks of the server since the last call: its hands on mines
    /// and traps, and the button it pressed in a trap's box.
    pub fn take_rig_asks(&mut self) -> Vec<(FormId, Option<i32>)> {
        if let Some(rig) = self.rigs.shown {
            match self.message_box.as_ref().filter(|b| b.owner.as_deref() == Some(owner(rig).as_str())).map(|b| b.pressed) {
                Some(None) => {}
                Some(Some(button)) => {
                    self.message_box = None;
                    self.rigs.shown = None;
                    self.rigs.asks.push((rig, Some(button)));
                }
                // Another box took its place: never answered.
                None => self.rigs.shown = None,
            }
        }
        std::mem::take(&mut self.rigs.asks)
    }

    /// An online server's: a script took `amount` off `actor`'s value `av`: kept for its
    /// player's game when it is a player's stand-in and `av` its health or a limb's.
    pub(crate) fn note_harm(&mut self, actor: FormId, by: Option<FormId>, av: u16, amount: f64) {
        if self.online_server && amount > 0.0 && amount.is_finite() && self.is_online_actor(actor) && (av == HEALTH || LIMB_CONDITIONS.contains(&av)) && self.rigs.harms.len() < HARMS_MAX {
            self.rigs.harms.push(Harm { player: actor, by: by.unwrap_or(FormId(0)), av, amount });
        }
    }

    /// A player's game: the server's world hurt limb `av` of this player by `amount`.
    pub fn harmed_limb(&mut self, av: u16, amount: f64) {
        if LIMB_CONDITIONS.contains(&av) && amount > 0.0 && amount.is_finite() && !crate::functions::actor::god_keeps_whole(self, FormId::PLAYER_REF, av) {
            *self.extra.entry(FormId::PLAYER_REF).or_default().av_damage.entry(av).or_default() += amount;
        }
    }
}
