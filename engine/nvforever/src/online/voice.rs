//! Voice chat on an online server (docs/design/online-server.md §26.145): the server's rule
//! and its passing on of the players' voices, and a player's side: its voice sent, the
//! others' heard from where they stand, and their mouths moving as they talk. The sound
//! itself (microphone, codec, playback) is `nvf_play::voice_chat`.
//!
//! - **The server's rule** (`--voice on|off`, `voice` in server.toml; on by default;
//!   `--voice-range`, `voice-range`, 2500 units, about 35 m): each player is told it
//!   (`repl::Effect::Voice`, with `standing`), and its game sends nothing and plays nothing
//!   while the server's voice is off.
//! - **Passing on** ([`share_voice`]): every [`super::HEARING_EVERY`] the server lists, for
//!   each player, the players in the same place within the voice range, and hands the list
//!   to the link, which passes each voice packet on at once as it comes
//!   (`nvf_net::net::Session::set_voice`); the server never decodes a voice. A player the
//!   operator muted (`mute <player>`, [`MUTED`]) is heard by nobody; it still hears the
//!   others.
//! - **A player's game** ([`voice_client`]): its frames taken from `VoiceChat::out` and
//!   sent; the voices heard handed to `VoiceChat::heard`; each other player's mouth placed
//!   (its newest state's feet and [`MOUTH_HEIGHT`], only those in this player's place);
//!   and the face of each one talking moved by how loud its voice is now ([`mouth_shapes`],
//!   the head's own `.tri` mouth morphs through `FaceMorphs`, as `lips.rs` draws a line's).
//!
//! Log: `voice: ...`.


/// A server's voice range by default (game units, about 35 m) [design].
pub const RANGE_DEFAULT: u16 = 2500;

/// An online server's `--voice` and `--voice-range` (main, at start).
pub(crate) static SERVER_VOICE: std::sync::OnceLock<(bool, u16)> = std::sync::OnceLock::new();

/// Note the server's voice rule (main, at start).
pub fn set_server_voice(on: bool, range: u16) {
    let _ = SERVER_VOICE.set((on, range));
}
