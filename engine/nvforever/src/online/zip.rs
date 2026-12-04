//! A zipped package unpacked once into the server's home (`online::packages`, §26.17). Only
//! what a package needs of the zip format [documented: PKWARE APPNOTE.TXT 6.3, sections 4.3.7
//! (local file header), 4.3.12 (central directory header), 4.3.16 (end of central
//! directory)]: entries stored (method 0) or deflated (method 8), no ZIP64, no encryption.
//! A zip holds its package at its top or in one folder; nothing is written outside the
//! package's own folder (`packages::plain_path`).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The largest file of a zipped package unpacked (bytes).
const MOST: u64 = 4 << 30;

struct Entry {
    name: String,
    method: u16,
    flags: u16,
    packed: u64,
    size: u64,
    at: u64,
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// The zip's entries, from its central directory.
fn entries(f: &mut std::fs::File) -> Result<Vec<Entry>, String> {
    let len = f.seek(SeekFrom::End(0)).map_err(|e| e.to_string())?;
    let tail = len.min(22 + 65535);
    let mut buf = vec![0u8; tail as usize];
    f.seek(SeekFrom::Start(len - tail)).map_err(|e| e.to_string())?;
    f.read_exact(&mut buf).map_err(|e| e.to_string())?;
    let end = (0..buf.len().saturating_sub(21)).rev().find(|&i| u32_at(&buf, i) == 0x0605_4b50).ok_or("not a zip (no end of its directory)")?;
    let count = u16_at(&buf, end + 10) as usize;
    let dir_size = u32_at(&buf, end + 12) as u64;
    let dir_at = u32_at(&buf, end + 16) as u64;
    if dir_at == 0xFFFF_FFFF || count == 0xFFFF {
        return Err("a ZIP64 zip is not read: zip it in a plain zip".into());
    }
    let mut dir = vec![0u8; dir_size.min(64 << 20) as usize];
    f.seek(SeekFrom::Start(dir_at)).map_err(|e| e.to_string())?;
    f.read_exact(&mut dir).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(count);
    let mut i = 0usize;
    for _ in 0..count {
        if i + 46 > dir.len() || u32_at(&dir, i) != 0x0201_4b50 {
            return Err("the zip's directory does not read".into());
        }
        let (flags, method) = (u16_at(&dir, i + 8), u16_at(&dir, i + 10));
        let (packed, size) = (u32_at(&dir, i + 20) as u64, u32_at(&dir, i + 24) as u64);
        let (n, x, c) = (u16_at(&dir, i + 28) as usize, u16_at(&dir, i + 30) as usize, u16_at(&dir, i + 32) as usize);
        let at = u32_at(&dir, i + 42) as u64;
        let raw = dir.get(i + 46..i + 46 + n).ok_or("the zip's directory does not read")?;
        // Bit 11: the name is UTF-8; otherwise code page 437, read here as UTF-8 where ASCII.
        let name = String::from_utf8_lossy(raw).replace('\\', "/");
        out.push(Entry { name, method, flags, packed, size, at });
        i += 46 + n + x + c;
    }
    Ok(out)
}

/// Where the package's files begin in the zip: `""` (at its top) or `"<folder>/"`, if it
/// holds a `mod.toml` there.
fn package_root(list: &[Entry]) -> Option<String> {
    let manifest = super::packages::MANIFEST;
    list.iter().map(|e| e.name.as_str()).filter_map(|n| n.strip_suffix(manifest)).find(|p| p.is_empty() || (p.ends_with('/') && p.matches('/').count() == 1)).map(str::to_string)
}

fn unpack_entry(f: &mut std::fs::File, e: &Entry, to: &Path) -> Result<(), String> {
    if e.flags & 1 != 0 {
        return Err(format!("{} is encrypted", e.name));
    }
    if e.size > MOST {
        return Err(format!("{} is larger than 4 GB", e.name));
    }
    let mut head = [0u8; 30];
    f.seek(SeekFrom::Start(e.at)).map_err(|x| x.to_string())?;
    f.read_exact(&mut head).map_err(|x| x.to_string())?;
    if u32_at(&head, 0) != 0x0403_4b50 {
        return Err(format!("{}: its header does not read", e.name));
    }
    let skip = u16_at(&head, 26) as i64 + u16_at(&head, 28) as i64;
    f.seek(SeekFrom::Current(skip)).map_err(|x| x.to_string())?;
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|x| format!("{}: {x}", dir.display()))?;
    }
    let mut out = std::fs::File::create(to).map_err(|x| format!("{}: {x}", to.display()))?;
    let packed = (&mut *f).take(e.packed);
    let wrote = match e.method {
        0 => std::io::copy(&mut packed.take(e.size), &mut out),
        8 => std::io::copy(&mut flate2::read::DeflateDecoder::new(packed).take(e.size + 1), &mut out),
        m => return Err(format!("{}: packed by method {m}, which is not read (stored or deflated only)", e.name)),
    }
    .map_err(|x| format!("{}: {x}", e.name))?;
    if wrote != e.size {
        return Err(format!("{}: {wrote} bytes unpacked, the zip says {}", e.name, e.size));
    }
    Ok(())
}

/// Zip `zip` unpacked into `cache/<name>-<hash>/` once (`None`: it holds no package), each
/// file a plain path under the package's folder. An earlier unpacking of the same bytes is
/// used again.
pub fn unpack_package(zip: &Path, cache: &Path) -> Result<Option<PathBuf>, String> {
    let (_, hash) = super::plugins::hash_file(zip).map_err(|e| e.to_string())?;
    let stem: String = zip.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default().chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).take(60).collect();
    let dest = cache.join(format!("{stem}-{}", &hash[..16]));
    if dest.join(super::packages::MANIFEST).is_file() {
        return Ok(Some(dest));
    }
    let mut f = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    let list = entries(&mut f)?;
    let Some(root) = package_root(&list) else { return Ok(None) };
    let part = cache.join(format!("{stem}-{}.part", &hash[..16]));
    let _ = std::fs::remove_dir_all(&part);
    fnv_install::guard_write(&part, None).map_err(|e| e.to_string())?;
    for e in &list {
        let Some(rel) = e.name.strip_prefix(&root) else { continue };
        if rel.is_empty() || rel.ends_with('/') {
            continue;
        }
        if !super::packages::plain_path(rel) {
            return Err(format!("{} is not a plain path in the package", e.name));
        }
        unpack_entry(&mut f, e, &part.join(rel))?;
    }
    std::fs::rename(&part, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(Some(dest))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A zip of `files` (name, bytes, deflated), as a zip tool writes one.
    pub(crate) fn zip_of(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
        use std::io::Write;
        let mut out = Vec::new();
        let mut dir = Vec::new();
        for (name, data, deflate) in files {
            let packed = if *deflate {
                let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                e.write_all(data).unwrap();
                e.finish().unwrap()
            } else {
                data.to_vec()
            };
            let at = out.len() as u32;
            let method: u16 = if *deflate { 8 } else { 0 };
            let mut head = Vec::new();
            head.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            head.extend_from_slice(&[20, 0, 0, 0]);
            head.extend_from_slice(&method.to_le_bytes());
            head.extend_from_slice(&[0; 8]);
            head.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            head.extend_from_slice(&(data.len() as u32).to_le_bytes());
            head.extend_from_slice(&(name.len() as u16).to_le_bytes());
            head.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&head);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&packed);
            dir.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            dir.extend_from_slice(&[20, 0, 20, 0, 0, 0]);
            dir.extend_from_slice(&method.to_le_bytes());
            dir.extend_from_slice(&[0; 8]);
            dir.extend_from_slice(&(packed.len() as u32).to_le_bytes());
            dir.extend_from_slice(&(data.len() as u32).to_le_bytes());
            dir.extend_from_slice(&(name.len() as u16).to_le_bytes());
            dir.extend_from_slice(&[0; 12]);
            dir.extend_from_slice(&at.to_le_bytes());
            dir.extend_from_slice(name.as_bytes());
        }
        let dir_at = out.len() as u32;
        out.extend_from_slice(&dir);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
        out.extend_from_slice(&dir_at.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn a_zipped_package_is_unpacked_once_and_never_outside_its_folder() {
        let dir = std::env::temp_dir().join(format!("nvf-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let big = vec![7u8; 100_000];
        let zip = dir.join("Sample Pack.zip");
        std::fs::write(&zip, zip_of(&[("Sample/mod.toml", b"format = 1\nname = \"Sample\"\n", false), ("Sample/Sample.esp", b"plugin", true), ("Sample/meshes/a.nif", &big, true), ("Sample/meshes/", b"", false)])).unwrap();
        let cache = dir.join("cache");
        let got = unpack_package(&zip, &cache).unwrap().unwrap();
        assert_eq!(std::fs::read(got.join("meshes/a.nif")).unwrap(), big);
        assert_eq!(std::fs::read(got.join("Sample.esp")).unwrap(), b"plugin");
        assert_eq!(unpack_package(&zip, &cache).unwrap(), Some(got), "the same bytes: the same folder");
        let evil = dir.join("evil.zip");
        std::fs::write(&evil, zip_of(&[("mod.toml", b"format = 1\nname = \"E\"\n", false), ("../outside.esp", b"x", false)])).unwrap();
        assert!(unpack_package(&evil, &cache).is_err());
        assert!(!dir.join("outside.esp").exists());
        let none = dir.join("none.zip");
        std::fs::write(&none, zip_of(&[("readme.txt", b"x", false)])).unwrap();
        assert_eq!(unpack_package(&none, &cache).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
