//! An archive's fingerprint: a SHA-256 of what its files hold, by path, leaving out the
//! folders a translation of the game changes (docs/spec-notes/archive-fingerprint.md). The
//! online server compares the game's own archives by it, so that a player whose meshes,
//! textures or animations were changed (see-through walls, faster animations) does not play
//! there, while a copy of the game in another language does (private fork,
//! docs/design/online-server.md §26.24). `fnvtool archives fingerprint` prints it.
//!
//! What goes in, for each file the caller keeps, in the order of its lower-case path with
//! `\` between folders: the path, a zero byte, and the SHA-256 of the file's decoded bytes
//! (decompressed, the embedded name stripped: how it is stored is not what it holds). A
//! top folder's digest (`meshes`, `textures`…) is the SHA-256 of its files' entries; the
//! archive's is the SHA-256 of [`FORMAT`] and, for each top folder by name, its name, a zero
//! byte, its file count (8 bytes, little-endian) and its digest.

use crate::{Archive, BsaError};
use fnv_util::sha256::{digest, to_hex, Stream};
use std::path::Path;

/// The format's name, hashed first: a change to what goes in changes every fingerprint.
pub const FORMAT: &str = "nvf-archive-fingerprint-1";

/// The folders an online server's player keeps its own of, and that the fingerprint
/// leaves out ([`counted`]): what a copy of the game in another language changes (voices,
/// the menus' layouts and fonts, the interface's pictures), and what cannot help a cheat
/// (music, radio songs, videos, the original's shader packages) [design: online-server.md
/// §26.24; hypothesis: a translation changes nothing else of the archives, not measured
/// against another language's copy].
pub const OWN_FOLDERS: [&str; 8] = ["sound\\voice\\", "menus\\", "fonts\\", "textures\\interface\\", "music\\", "sound\\songs\\", "video\\", "shaders\\"];

/// Whether a file of [`key`] goes in a fingerprint: it is not in one of [`OWN_FOLDERS`].
pub fn counted(key: &str) -> bool {
    !OWN_FOLDERS.iter().any(|f| key.starts_with(f))
}

/// One top folder's part of a fingerprint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderPrint {
    /// The top folder, lower case (`meshes`).
    pub name: String,
    pub files: u64,
    pub sha256: String,
}

/// An archive's fingerprint (module notes).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchivePrint {
    pub sha256: String,
    /// The files that went in.
    pub files: u64,
    /// By top folder, by name.
    pub folders: Vec<FolderPrint>,
}

/// A path as the fingerprint takes it: lower case, `\` between folders.
pub fn key(path: &str) -> String {
    path.replace('/', "\\").to_ascii_lowercase()
}

/// The fingerprint of the archive at `path`, of the files whose [`key`] `keep` takes.
pub fn fingerprint(path: &Path, keep: impl Fn(&str) -> bool) -> Result<ArchivePrint, BsaError> {
    let mut a = Archive::open(path)?;
    a.check_tables()?;
    let mut chosen: Vec<(String, crate::FileRecord)> = a.entries().map(|e| (key(&e.path()), e.record.clone())).filter(|(k, _)| keep(k)).collect();
    chosen.sort_by(|x, y| x.0.cmp(&y.0));
    // Read in the archive's own order (one pass over the file), hashed on all threads.
    let mut by_offset: Vec<usize> = (0..chosen.len()).collect();
    by_offset.sort_by_key(|&i| chosen[i].1.offset);
    let recs: Vec<crate::FileRecord> = by_offset.iter().map(|&i| chosen[i].1.clone()).collect();
    let decoded = a.decode_files(&recs, digest);
    let mut digests = vec![[0u8; 32]; chosen.len()];
    for (i, d) in by_offset.into_iter().zip(decoded) {
        digests[i] = d?.0;
    }
    Ok(combine(chosen.iter().map(|(k, _)| k.as_str()).zip(digests.iter())))
}

/// The fingerprint of files given as `(key, SHA-256 of the decoded bytes)`, in key order.
pub fn combine<'a>(files: impl Iterator<Item = (&'a str, &'a [u8; 32])>) -> ArchivePrint {
    let mut folders: Vec<(String, u64, Stream)> = Vec::new();
    let mut n = 0u64;
    for (k, d) in files {
        let top = k.split('\\').next().unwrap_or("").to_string();
        if folders.last().is_none_or(|(t, _, _)| *t != top) {
            folders.push((top, 0, Stream::new()));
        }
        let (_, count, h) = folders.last_mut().expect("pushed above");
        h.update(k.as_bytes());
        h.update(&[0]);
        h.update(d);
        *count += 1;
        n += 1;
    }
    let mut whole = Stream::new();
    whole.update(FORMAT.as_bytes());
    let folders: Vec<FolderPrint> = folders
        .into_iter()
        .map(|(name, files, h)| {
            let sha = h.finish();
            whole.update(name.as_bytes());
            whole.update(&[0]);
            whole.update(&files.to_le_bytes());
            whole.update(&sha);
            FolderPrint { name, files, sha256: to_hex(&sha) }
        })
        .collect();
    ArchivePrint { sha256: to_hex(&whole.finish()), files: n, folders }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{encode_block, flags, write_archive, WriteFile, WriteFolder};

    fn archive(dir: &Path, name: &str, files: &[(&str, &str, &[u8], bool)]) -> std::path::PathBuf {
        let mut folders: Vec<WriteFolder> = Vec::new();
        for (folder, file, data, compressed) in files {
            let f = WriteFile { name: file.as_bytes().to_vec(), size_flag_bits: if *compressed { crate::SIZE_COMPRESSION_TOGGLE } else { 0 }, data: encode_block(data, *compressed, None) };
            match folders.iter_mut().find(|w| w.name == folder.as_bytes()) {
                Some(w) => w.files.push(f),
                None => folders.push(WriteFolder { name: folder.as_bytes().to_vec(), files: vec![f] }),
            }
        }
        let mut bytes = Vec::new();
        write_archive(&mut bytes, flags::DIR_NAMES | flags::FILE_NAMES, 0x3, 0, &folders).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn the_same_files_stored_otherwise_print_the_same_and_a_changed_mesh_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let wall: &[u8] = b"a wall's mesh";
        let a = archive(dir.path(), "a.bsa", &[("meshes\\walls", "wall.nif", wall, false), ("sound\\voice\\x", "hello.ogg", b"hello", false)]);
        // The same mesh compressed, another voice line (another language).
        let b = archive(dir.path(), "b.bsa", &[("meshes\\walls", "wall.nif", wall, true), ("sound\\voice\\x", "hello.ogg", b"hola", false)]);
        let c = archive(dir.path(), "c.bsa", &[("meshes\\walls", "wall.nif", b"a wall's mesh, see-through", false), ("sound\\voice\\x", "hello.ogg", b"hello", false)]);
        let keep = counted;
        let (pa, pb, pc) = (fingerprint(&a, keep).unwrap(), fingerprint(&b, keep).unwrap(), fingerprint(&c, keep).unwrap());
        assert_eq!(pa, pb, "another language's voices and another way of storing are the same");
        assert_ne!(pa.sha256, pc.sha256);
        assert_eq!(pa.files, 1);
        assert_eq!(pa.folders.len(), 1);
        assert_eq!(pa.folders[0].name, "meshes");
        assert_ne!(pa.folders[0].sha256, pc.folders[0].sha256);
        // Everything kept: the voices differ.
        assert_ne!(fingerprint(&a, |_| true).unwrap().sha256, fingerprint(&b, |_| true).unwrap().sha256);
    }

    #[test]
    fn an_archive_with_nothing_kept_prints_no_folders() {
        let dir = tempfile::tempdir().unwrap();
        let a = archive(dir.path(), "a.bsa", &[("sound\\voice\\x", "hello.ogg", b"hello", false)]);
        let p = fingerprint(&a, counted).unwrap();
        assert_eq!((p.files, p.folders.len()), (0, 0));
    }
}
