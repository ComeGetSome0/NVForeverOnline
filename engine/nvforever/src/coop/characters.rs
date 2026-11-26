//! Characters kept by an online server (private fork, docs/design/online-server.md §5.3,
//! §16, phase P7, D7).
//!
//! - **The server** opens its database (`nvf_store`, `server.sqlite3` in its home) at
//!   start. When a player asks (a part of `total` 0 from it), it looks its character up
//!   by the player's name and sends it, in parts (`net::Progress::CharacterPart`), or a
//!   part of `total` 0: none is kept. A character a player sends is checked (it reads back as a co-op player
//!   record) and kept, replacing the last, in one transaction; each is logged in the
//!   database's audit.
//! - **The client** asks every [`ASK_EVERY`] until the server answers (a request sent
//!   when the player joins may come before its game takes it), puts the character it is sent on its own player
//!   (`fnv_game::coop::CoopPlayer::put_on_game`), or keeps the one it has when none is
//!   kept, and only then sends its own: [`SAVE_EVERY`] after, and every [`SAVE_EVERY`]
//!   while it plays, so a new client's fresh character never replaces a kept one.
//! - **What is sent**: `CoopPlayer::copy_of_player` as JSON, zlib-compressed, in parts of
//!   at most [`PART`] bytes.
//!
//! Not yet [design, later P7 steps and A1]: characters by account (the player's name is
//! the key until registration); a character sent when a player leaves (every minute
//! until then); the server's own inventories, from which a client's items would come.

use super::Coop;
use bevy::prelude::*;
use nvf_coop::net;
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// How often a client sends its character, and how long after it is ready.
pub const SAVE_EVERY: Duration = Duration::from_secs(60);
/// How often a client asks for its character until the server answers.
pub const ASK_EVERY: Duration = Duration::from_secs(3);
/// The largest part of a character sent at once (bytes).
pub const PART: usize = 900;

/// One character's parts heard so far.
#[derive(Default)]
struct Parts {
    total: u16,
    got: BTreeMap<u16, Vec<u8>>,
}

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Kept {
    /// The server's database (a connection is not shared between threads: Bevy's resources
    /// are).
    store: Option<std::sync::Mutex<nvf_store::Store>>,
    store_tried: bool,
    /// The server: players whose kept character was sent, by id.
    answered: std::collections::BTreeSet<u8>,
    /// Parts heard, by sender and serial.
    parts: BTreeMap<(u8, u32), Parts>,
    /// Heard, for [`keep_characters`].
    pub heard: Vec<(u8, net::Progress)>,
    /// The client: the server answered (a character put on, or none kept), and when this
    /// client last sent its own.
    ready: Option<Instant>,
    sent: Option<Instant>,
    asked: Option<Instant>,
    serial: u32,
}

/// The database's path: `server.sqlite3` in the home this game runs with.
fn store_path() -> Option<std::path::PathBuf> {
    fnv_install::EngineHome::user().map(|h| h.root.join("server.sqlite3"))
}

fn compress(bytes: &[u8]) -> Vec<u8> {
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = z.write_all(bytes);
    z.finish().unwrap_or_default()
}

fn decompress(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(bytes).read_to_end(&mut out).ok()?;
    Some(out)
}

/// `bytes` as the parts of `serial` for player `to`.
fn parts(to: u8, serial: u32, bytes: &[u8]) -> Vec<net::Progress> {
    let chunks: Vec<&[u8]> = bytes.chunks(PART).collect();
    let total = chunks.len() as u16;
    chunks.into_iter().enumerate().map(|(i, c)| net::Progress::CharacterPart { to, serial, index: i as u16, total, bytes: c.to_vec() }).collect()
}

/// Take part `index` of `total` of `serial` from `id`; the whole character's compressed
/// bytes once every part is in.
fn take_part(kept: &mut Kept, id: u8, serial: u32, index: u16, total: u16, bytes: Vec<u8>) -> Option<Vec<u8>> {
    let p = kept.parts.entry((id, serial)).or_default();
    p.total = total;
    p.got.insert(index, bytes);
    if p.got.len() < total as usize {
        return None;
    }
    let p = kept.parts.remove(&(id, serial))?;
    // Older serials of this sender will never be finished.
    kept.parts.retain(|(i, s), _| *i != id || *s > serial);
    Some(p.got.into_values().flatten().collect())
}

/// Each frame (module notes).
pub fn keep_characters(mut coop: ResMut<Coop>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, mut sim: Option<ResMut<nvf_play::sim::SimState>>) {
    let coop = &mut *coop;
    let Some(link) = coop.link.as_ref() else {
        coop.characters = Kept::default();
        return;
    };
    let server = super::server();
    let host = link.is_host();
    let heard = std::mem::take(&mut coop.characters.heard);
    let mut out: Vec<net::Progress> = Vec::new();
    if server && host {
        let k = &mut coop.characters;
        if !k.store_tried {
            k.store_tried = true;
            match store_path().map(|p| (nvf_store::Store::open(&p), p)) {
                Some((Ok(s), p)) => {
                    info!("characters: the server's database is {} ({} characters kept)", p.display(), s.characters().map_or(0, |c| c.len()));
                    k.store = Some(std::sync::Mutex::new(s));
                }
                Some((Err(e), p)) => error!("characters: the server's database {} could not be opened: {e}", p.display()),
                None => error!("characters: no home folder for the server's database"),
            }
        }
        // A player that left asks again when it comes back.
        k.answered.retain(|id| coop.peers.contains_key(id));
        // Characters players sent, and their requests.
        for (id, what) in heard {
            let net::Progress::CharacterPart { serial, index, total, bytes, .. } = what else { continue };
            // A player asks for its kept character.
            if total == 0 {
                let name = coop.peers.get(&id).map(|q| q.name.clone()).unwrap_or_default();
                let Some(mut store) = k.store.as_ref().and_then(|m| m.lock().ok()) else { continue };
                if name.is_empty() {
                    continue;
                }
                let first = k.answered.insert(id);
                match store.load_character(&name) {
                    Ok(Some(bytes)) => {
                        info!("characters: {name} (player {id}) comes back: {} bytes in {} parts", bytes.len(), bytes.len().div_ceil(PART));
                        if first {
                            let _ = store.audit("join", &name, "kept character sent");
                        }
                        k.serial = k.serial.wrapping_add(1);
                        out.extend(parts(id, k.serial, &bytes));
                    }
                    Ok(None) => {
                        info!("characters: {name} (player {id}) is new here: no character kept");
                        if first {
                            let _ = store.audit("join", &name, "new character");
                        }
                        out.push(net::Progress::CharacterPart { to: id, serial: 0, index: 0, total: 0, bytes: Vec::new() });
                    }
                    Err(e) => error!("characters: {name}'s character could not be read: {e}"),
                }
                continue;
            }
            let Some(whole) = take_part(k, id, serial, index, total, bytes) else { continue };
            let name = coop.peers.get(&id).map(|q| q.name.clone()).unwrap_or_default();
            // Kept only when it reads back as a character.
            let ok = decompress(&whole).is_some_and(|j| serde_json::from_slice::<fnv_game::coop::CoopPlayer>(&j).is_ok());
            match (ok, name.is_empty(), k.store.as_ref().and_then(|m| m.lock().ok())) {
                (true, false, Some(mut store)) => match store.save_character(&name, &whole) {
                    Ok(()) => {
                        info!("characters: {name}'s character kept ({} bytes)", whole.len());
                        let _ = store.audit("save", &name, &format!("{} bytes", whole.len()));
                    }
                    Err(e) => error!("characters: {name}'s character could not be kept: {e}"),
                },
                (false, _, _) => warn!("characters: player {id} sent a character that does not read back: not kept"),
                _ => {}
            }
        }
    } else if !host && coop.peers.get(&0).and_then(|p| p.samples.back()).is_some_and(|&(_, s)| s.more & net::more_flag::GHOST != 0) {
        let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
        let me = link.id();
        let k = &mut coop.characters;
        for (_, what) in heard {
            let net::Progress::CharacterPart { to, serial, index, total, bytes } = what else { continue };
            if Some(to) != me || k.ready.is_some() {
                continue;
            }
            if total == 0 {
                info!("characters: the server keeps no character for this player: this one is kept from now on");
                k.ready = Some(Instant::now());
                continue;
            }
            let Some(whole) = take_part(k, 0, serial, index, total, bytes) else { continue };
            let player = decompress(&whole).and_then(|j| serde_json::from_slice::<fnv_game::coop::CoopPlayer>(&j).ok());
            let put = match (player, sim.as_deref_mut()) {
                (Some(p), Some(sim)) => nvf_play::script::with_world(rt, sim, |rt| p.put_on_game(&mut rt.game)),
                (None, _) => Err("the kept character does not read".into()),
                (_, None) => Err("no simulation world".into()),
            };
            match put {
                Ok(()) => info!("characters: the server's kept character is this player's now (level {:?}, {} XP)", rt.game.player.level, rt.game.player.xp),
                Err(e) => warn!("characters: the kept character was not put on: {e}"),
            }
            k.ready = Some(Instant::now());
        }
        // Ask for this player's kept character until the server answers.
        if k.ready.is_none() && k.asked.is_none_or(|t| t.elapsed() >= ASK_EVERY) {
            k.asked = Some(Instant::now());
            out.push(net::Progress::CharacterPart { to: 0, serial: 0, index: 0, total: 0, bytes: Vec::new() });
        }
        // This player's character to keep, once the server answered.
        if let Some(ready) = k.ready {
            let due = match k.sent {
                Some(t) => t.elapsed() >= SAVE_EVERY,
                None => ready.elapsed() >= Duration::from_secs(5),
            };
            if due {
                // In the played world (`nvf_play::script::with_world`): outside it the
                // runtime holds a stand-in with no player.
                let copy = sim.as_deref_mut().and_then(|sim| nvf_play::script::with_world(rt, sim, |rt| fnv_game::coop::CoopPlayer::copy_of_player(&rt.game, 2)));
                if copy.is_none() {
                    warn!("characters: this player's character could not be copied");
                }
                if let Some(p) = copy {
                    let bytes = compress(&serde_json::to_vec(&p).unwrap_or_default());
                    k.serial = k.serial.wrapping_add(1);
                    info!("characters: this player's character sent to the server ({} bytes)", bytes.len());
                    out.extend(parts(0, k.serial, &bytes));
                }
                k.sent = Some(Instant::now());
            }
        }
    }
    for what in out {
        link.send_progress(what);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_goes_in_parts_and_comes_back_whole_in_any_order() {
        let bytes: Vec<u8> = (0..2500u32).map(|i| (i * 7 % 251) as u8).collect();
        let sent = parts(3, 9, &bytes);
        assert_eq!(sent.len(), 3);
        let mut k = Kept::default();
        let mut whole = None;
        for p in sent.into_iter().rev() {
            if let net::Progress::CharacterPart { serial, index, total, bytes, .. } = p {
                whole = take_part(&mut k, 3, serial, index, total, bytes).or(whole);
            }
        }
        assert_eq!(whole.as_deref(), Some(&bytes[..]));
        assert_eq!(decompress(&compress(b"courier")).as_deref(), Some(&b"courier"[..]));
    }
}
