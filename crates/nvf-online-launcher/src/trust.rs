//! Whose build it is (docs/design/online-server.md §26.193). The server's file port is
//! plain HTTP: the list and the files come unprotected, and the hashes in the list say
//! only that a file is the one the list names. So the server's owner signs the build:
//!
//! - `nvfo-publish` writes [`SIGNATURE`] into the build's folder before it lists it: the
//!   build's own list (`nvf-build 1`, `id`, a line a file: hash, size, path; the signature's
//!   own file left out) and a last line `signature <hex>`, an Ed25519 signature of every
//!   byte before that line by the owner's signing key (`sign-key` in nvfo-publish.ini, on
//!   the owner's computer only).
//! - The launcher holds the owner's public keys ([`OWNER_KEYS`], built in). It takes the
//!   server's list only for finding the signature's file, checks the signature, and then
//!   fetches only what the signed list names with the same hash and size. A build with no
//!   signature, a wrong one or another build's is not taken at all.
//!
//! A server on this computer (127.0.0.1, localhost) is not checked: nobody stands between.
//! A launcher built with no key checks nothing (another server's owner builds its own in).

use crate::update::{parse_manifest, Entry};
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};

/// The file of a build's folder holding its signed list.
pub const SIGNATURE: &str = "build-signature.txt";
/// The line of nvfo-publish.ini holding the signing key.
pub const SIGN_KEY: &str = "sign-key";

/// The public keys of who may sign this launcher's builds (hex, 32 bytes each): any one
/// of them. More than one while a key is being changed. Empty: builds are not checked.
// The NVForever Online server's owner (made on the owner's computer 2026-12-19; its signing key is
// in that computer's nvfo-publish.ini only).
pub const OWNER_KEYS: &[&str] = &["4f3a4d7ec2719dcda56480730b287581f068ad5da370d50ef94616e72194c906"];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let t = text.trim();
    if t.len() != N * 2 || !t.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&t[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// A new signing key from the system's random bytes: (the key to keep secret, its public
/// key), both hex.
pub fn make_key() -> Result<(String, String), String> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| format!("the system gave no random bytes: {e}"))?;
    let key = SigningKey::from_bytes(&seed);
    Ok((hex(&seed), hex(key.verifying_key().as_bytes())))
}

/// The public key of signing key `secret` (hex).
pub fn public_of(secret: &str) -> Result<String, String> {
    let seed = unhex::<32>(secret).ok_or("the sign-key is not 64 hex digits")?;
    Ok(hex(SigningKey::from_bytes(&seed).verifying_key().as_bytes()))
}

/// `list` (a build's list as text) with its signature by `secret` as the last line.
pub fn sign(list: &str, secret: &str) -> Result<String, String> {
    let seed = unhex::<32>(secret).ok_or("the sign-key is not 64 hex digits")?;
    let signature = SigningKey::from_bytes(&seed).sign(list.as_bytes());
    Ok(format!("{list}signature {}\n", hex(&signature.to_bytes())))
}

/// The list inside a signature's file, when one of `keys` signed it.
pub fn verified<'a>(file: &'a str, keys: &[&str]) -> Result<&'a str, String> {
    let (list, last) = file.trim_end_matches(['\r', '\n']).rsplit_once('\n').ok_or("the build's signature does not read")?;
    let signature = last.strip_prefix("signature ").and_then(unhex::<64>).ok_or("the build's signature does not read")?;
    let list = &file[..list.len() + 1];
    let signature = Signature::from_bytes(&signature);
    let signed = keys.iter().filter_map(|k| unhex::<32>(k)).filter_map(|k| VerifyingKey::from_bytes(&k).ok()).any(|k| k.verify(list.as_bytes(), &signature).is_ok());
    if signed {
        Ok(list)
    } else {
        Err("the build's signature is not the server's owner's: nothing of it is taken. If the owner changed the signing key, a new launcher is needed (ask the owner)".into())
    }
}

/// Whether `address` (as the player typed it) is this computer.
pub fn is_local(address: &str) -> bool {
    let host = address.trim().rsplit_once(':').map_or(address.trim(), |(h, _)| h);
    host.eq_ignore_ascii_case("localhost") || host.starts_with("127.") || host == "[::1]"
}

/// Of the server's list (`id`, `entries`), what the signed list in `file` names with the
/// same hash and size, with the signature's own file; how many of the server's were left
/// out. An error when the signature is not one of `keys`' or is another build's.
pub fn signed_only(id: &str, entries: Vec<Entry>, file: &str, keys: &[&str]) -> Result<(Vec<Entry>, usize), String> {
    let (signed_id, signed) = parse_manifest(verified(file, keys)?)?;
    if signed_id != id {
        return Err(format!("the server says its build is {id}, the owner signed {signed_id}: nothing of it is taken"));
    }
    let before = entries.len();
    let kept: Vec<Entry> = entries.into_iter().filter(|e| e.path.eq_ignore_ascii_case(SIGNATURE) || signed.iter().any(|s| s.path == e.path && s.sha256 == e.sha256 && s.size == e.size)).collect();
    let left = before - kept.len();
    Ok((kept, left))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f";

    fn entry(sha: &str, size: u64, path: &str) -> Entry {
        Entry { sha256: sha.repeat(32), size, path: path.into() }
    }

    #[test]
    fn a_list_signed_by_the_owner_is_taken_and_no_other() {
        let public = public_of(SECRET).unwrap();
        let list = format!("nvf-build 1\nid abc\n{} 3 game.exe\n{} 5 lang/en.toml\n", "aa".repeat(32), "bb".repeat(32));
        let file = sign(&list, SECRET).unwrap();
        assert_eq!(verified(&file, &[public.as_str()]), Ok(list.as_str()));
        // Windows line ends at the file's end, and a second key beside the owner's.
        let (_, other) = make_key().unwrap();
        assert!(verified(&format!("{}\r\n", file.trim_end()), &[other.as_str(), public.as_str()]).is_ok());
        // Another key, no key, a changed list, no signature.
        assert!(verified(&file, &[other.as_str()]).is_err());
        assert!(verified(&file, &[]).is_err());
        assert!(verified(&file.replace("3 game.exe", "4 game.exe"), &[public.as_str()]).is_err());
        assert!(verified(&list, &[public.as_str()]).is_err());
        assert!(sign(&list, "zz").is_err());
    }

    #[test]
    fn only_what_the_owner_signed_is_fetched() {
        let public = public_of(SECRET).unwrap();
        let list = format!("nvf-build 1\nid abc\n{} 3 game.exe\n{} 5 lang/en.toml\n", "aa".repeat(32), "bb".repeat(32));
        let file = sign(&list, SECRET).unwrap();
        // The server lists a changed game.exe, a file the owner never signed, and the rest.
        let served = vec![entry("cc", 3, "game.exe"), entry("bb", 5, "lang/en.toml"), entry("dd", 9, "extra.dll"), entry("ee", 200, SIGNATURE)];
        let (kept, left) = signed_only("abc", served, &file, &[public.as_str()]).unwrap();
        assert_eq!(kept.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["lang/en.toml", SIGNATURE]);
        assert_eq!(left, 2);
        // Another build's signature (an older, signed build served again under a new name).
        assert!(signed_only("abd", vec![entry("aa", 3, "game.exe")], &file, &[public.as_str()]).unwrap_err().contains("signed abc"));
    }

    #[test]
    fn this_computer_is_told_from_the_others() {
        assert!(is_local("127.0.0.1") && is_local("localhost:47960") && is_local(" 127.0.0.1:5000 "));
        assert!(!is_local("62.83.55.20") && !is_local("example.org:47960") && !is_local("localhost.example.org"));
    }
}
