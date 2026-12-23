//! An online server's rules for its players' characters (docs/design/online-server.md
//! §26.25): Hardcore mode, the XP multiplier and an admin's godmode.
//!
//! - **Hardcore** (`--hardcore`, `hardcore` in server.toml): the server's world plays by it
//!   (the weight of ammunition, the effects whose conditions ask for it), and each player's
//!   game is told (`repl::Effect::Standing`) and plays by it whatever its own setting
//!   (`nvf_play::hardcore::force`): the needs (water, food, sleep) are still counted by the
//!   player's game (client-trust-gaps item 8), as before.
//! - **The XP multiplier** (`--xp-multiplier`, `xp-multiplier`): the XP the server's events
//!   give a player is multiplied before its perks (`characters::Kept::earned`); the player's
//!   game takes the server's total as before.
//! - **Godmode** (`online::roles`): an admin's stand-in in godmode takes no damage on the
//!   server (`fnv_game::Game::online_gods`), and its game is told so it takes none either
//!   (the game's own god mode, `tgm`'s: `nvf_play::combat::set_god_mode`).
//!
//! - **Name tags** (`--nametag-range`, `nametag-range`, §26.38): how far away the other
//!   players' name tags (and their bars) are seen at most, told each player with the
//!   above (`repl::Effect::TagRange`, an item of its own) and kept by its game whatever its
//!   own setting (`nvf_play::world_marks::ServerTagRange`).
//!
//! - **Quick slots and healing items** (`quick-use-ap`, `heal-cooldown-seconds`, §26.141):
//!   what an aid item used from a quick slot costs in Action Points and how long healing
//!   items wait between uses, told each player in an item of its own
//!   (`repl::Effect::QuickUse`) and kept by its game (`nvf_play::online::quick_use`); the
//!   server checks the same itself (`characters`).
//! - **Things that stand still** (`--still-things`, `still-things`, §26.253): which placed
//!   things do not move, told in an item of its own (`repl::Effect::Still`) and kept by its
//!   game (`nvf_play::online::still_things`) as the server keeps them.
//! - **An admin's flying and invisibility** (`online::roles`, §26.154): told that admin in
//!   an item of its own (`repl::Effect::Admin`); its game flies through everything at
//!   that many times its run (`nvf_play::player::NoClip`, `FlySpeed`) and, flying no
//!   more, is put on the ground under it. An invisible admin's stand-in is a ghost on the
//!   server (no NPC detects or fights it); what keeps it from the other players is the
//!   server's (`world::share_interest`).
//! - **Voice chat** (`--voice`, `--voice-range`, §26.145): told each player with the above
//!   (`repl::Effect::Voice`, an item of its own; `voice`).
//!
//! Log: `standing: ...`.


/// What the server last told each player's session: (Hardcore, godmode, flying at that
/// many times its run or 0, invisible). By session, not by slot: a new player in a slot
/// is told its own (stage 5).
pub type Sent = std::collections::BTreeMap<nvf_net::sessions::SessionId, (bool, bool, u8, bool)>;
