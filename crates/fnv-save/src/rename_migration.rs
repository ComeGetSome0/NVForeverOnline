//! One-shot migration of online stage 9 (docs/design/online-server.md §26.58): the files an
//! older build wrote under the mode's old name are converted once to this build's names, then
//! only this build's are read. **Remove this module** (and its callers: nvforever's start,
//! `fnvtool online migrate`, nvf-store's schema 11) in the first release after the one that
//! carries stage 9, once every install has started that release at least once.
//!
//! What it converts, each idempotent (a converted file is left as it is):
//!
//! - **Saves** (container 1 → [`crate::CONTAINER_VERSION`]): the header's format and its key
//!   of players 2–4, the body's format, the game snapshot's key of players 2–4, the engine
//!   part's format, its key of players 2–4 and its `extra` map head. Everything else in the
//!   file is carried over as it is (the conversion works on the JSON tree, so a field this
//!   build does not know is never dropped). The file is checked after it is written and the
//!   old one is kept in a backup folder.
//! - **A home's other files** ([`migrate_home`]): the session token's file name, the
//!   settings key of the Pip-Boy's live mode.

use crate::{SaveError, BODY_FORMAT, CONTAINER_VERSION, ENGINE_FORMAT, HEADER_FORMAT, MAGIC};
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};

/// The container version of the saves before stage 9.
pub const OLD_CONTAINER: u32 = 1;
const OLD_HEADER_FORMAT: &str = "nvf.save.header/1";
const OLD_BODY_FORMAT: &str = "nvf.save.body/1";
const OLD_ENGINE_FORMAT: &str = "nvf.engine.state/1";
/// The old key of players 2–4 (header, game snapshot, engine part), and its new one.
const OLD_KEY: &str = "coop";
const NEW_KEY: &str = "online";
/// The engine part's `extra` key of the online map head, old and new.
const OLD_MAP_HEAD: &str = "coop_map_head";
pub const NEW_MAP_HEAD: &str = "online_map_head";
/// The folder (in the saves' folder) the converted saves' old files are kept in.
pub const BACKUP_DIR: &str = "before-online-rename";
/// A home's session token file, old and new name.
const OLD_TOKEN_FILE: &str = "coop-token.txt";
pub const NEW_TOKEN_FILE: &str = "online-token.txt";
/// The `[Settings]` key of the Pip-Boy's live mode in the home's INI, old and new.
const OLD_LIVE_KEY: &str = "PipBoyLiveInCoop";
pub const NEW_LIVE_KEY: &str = "PipBoyLiveOnline";

/// Rename `obj[old]` to `obj[new]`; an object holding both is refused (the conversion would
/// have to drop one).
fn rename_key(obj: &mut serde_json::Map<String, Value>, old: &str, new: &str, what: &str) -> Result<(), String> {
    if let Some(v) = obj.remove(old) {
        if obj.contains_key(new) {
            return Err(format!("{what} has both {old:?} and {new:?}"));
        }
        obj.insert(new.to_string(), v);
    }
    Ok(())
}

fn object<'a>(v: &'a mut Value, what: &str) -> Result<&'a mut serde_json::Map<String, Value>, String> {
    v.as_object_mut().ok_or_else(|| format!("{what} is not a JSON object"))
}

/// `format` from `old` to `new`; any other value is refused.
fn reformat(obj: &mut serde_json::Map<String, Value>, old: &str, new: &str, what: &str) -> Result<(), String> {
    match obj.get("format").and_then(Value::as_str) {
        Some(f) if f == old => {
            obj.insert("format".into(), Value::String(new.into()));
            Ok(())
        }
        f => Err(format!("{what}'s format is {f:?}, not {old:?}")),
    }
}

/// A container 1 header's JSON, converted.
pub fn convert_header(v: &mut Value) -> Result<(), String> {
    let h = object(v, "the header")?;
    reformat(h, OLD_HEADER_FORMAT, HEADER_FORMAT, "the header")?;
    rename_key(h, OLD_KEY, NEW_KEY, "the header")
}

/// A container 1 body's JSON (`nvf.save.body/1`), converted.
pub fn convert_body(v: &mut Value) -> Result<(), String> {
    let b = object(v, "the body")?;
    reformat(b, OLD_BODY_FORMAT, BODY_FORMAT, "the body")?;
    let game = object(b.get_mut("game").ok_or("the body has no game")?, "the game")?;
    rename_key(game, OLD_KEY, NEW_KEY, "the game")?;
    let engine = object(b.get_mut("engine").ok_or("the body has no engine part")?, "the engine part")?;
    reformat(engine, OLD_ENGINE_FORMAT, ENGINE_FORMAT, "the engine part")?;
    rename_key(engine, OLD_KEY, NEW_KEY, "the engine part")?;
    if let Some(extra) = engine.get_mut("extra") {
        rename_key(object(extra, "the engine part's extra")?, OLD_MAP_HEAD, NEW_MAP_HEAD, "the engine part's extra")?;
    }
    Ok(())
}

/// A save file's container version, if the bytes are a save.
pub fn container_of(bytes: &[u8]) -> Option<u32> {
    (bytes.len() >= 12 && &bytes[..8] == MAGIC).then(|| u32::from_le_bytes(bytes[8..12].try_into().expect("4 bytes")))
}

fn blocks(b: &[u8]) -> Result<[&[u8]; 3], String> {
    let mut at = 12;
    let mut out = [&b[..0]; 3];
    for o in &mut out {
        let n = b.get(at..at + 4).ok_or("truncated")?;
        let n = u32::from_le_bytes(n.try_into().expect("4 bytes")) as usize;
        *o = b.get(at + 4..at + 4 + n).ok_or("truncated")?;
        at += 4 + n;
    }
    Ok(out)
}

fn put(out: &mut Vec<u8>, bytes: &[u8]) {
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(bytes);
}

/// A save's bytes converted to this build's container: `Ok(None)` when they are already of
/// it, `Err` when they are not a save or the conversion cannot keep everything. The new bytes
/// are checked: their header reads as this build's, and their body's JSON is the converted
/// tree, field for field.
pub fn convert_bytes(bytes: &[u8]) -> Result<Option<Vec<u8>>, String> {
    match container_of(bytes) {
        Some(CONTAINER_VERSION) => return Ok(None),
        Some(OLD_CONTAINER) => {}
        Some(v) => return Err(format!("container version {v}, neither {OLD_CONTAINER} nor {CONTAINER_VERSION}")),
        None => return Err("not an NVForever save".into()),
    }
    let [head, shot, body] = blocks(bytes)?;
    let mut head: Value = serde_json::from_slice(head).map_err(|e| format!("the header: {e}"))?;
    convert_header(&mut head)?;
    let mut body: Value = serde_json::from_slice(body).map_err(|e| format!("the body: {e}"))?;
    convert_body(&mut body)?;
    let head_bytes = serde_json::to_vec(&head).map_err(|e| e.to_string())?;
    let body_bytes = serde_json::to_vec(&body).map_err(|e| e.to_string())?;
    let mut out = Vec::with_capacity(bytes.len() + 16);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&CONTAINER_VERSION.to_le_bytes());
    put(&mut out, &head_bytes);
    put(&mut out, shot);
    put(&mut out, &body_bytes);
    // The check: this build's reader takes the new bytes, and their JSON is the converted
    // tree, every field (those this build does not know too).
    crate::decode(Path::new("converted"), &out, true).map_err(|e| format!("the converted save does not read back: {e}"))?;
    let [h2, s2, b2] = blocks(&out)?;
    let same = |a: &[u8], v: &Value| serde_json::from_slice::<Value>(a).is_ok_and(|r| &r == v);
    if !same(h2, &head) || s2 != shot || !same(b2, &body) {
        return Err("the converted save differs from the conversion after reading it back".into());
    }
    Ok(Some(out))
}

/// What a folder's conversion did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Report {
    pub converted: Vec<PathBuf>,
    /// Already this build's (or not saves at all).
    pub kept: usize,
    pub failed: Vec<(PathBuf, String)>,
    /// Lines for the log (other files of a home).
    pub notes: Vec<String>,
}

impl Report {
    pub fn merge(&mut self, o: Report) {
        self.converted.extend(o.converted);
        self.kept += o.kept;
        self.failed.extend(o.failed);
        self.notes.extend(o.notes);
    }

    pub fn is_empty(&self) -> bool {
        self.converted.is_empty() && self.failed.is_empty() && self.notes.is_empty()
    }
}

/// Write `bytes` at `path` atomically (beside it as `.tmp`, then renamed over).
fn replace(path: &Path, bytes: &[u8]) -> Result<(), SaveError> {
    fnv_install::guard_write(path, None)?;
    let io = |e| SaveError::Io(path.to_path_buf(), e);
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        use std::io::Write;
        let mut f = fs::File::create(&tmp).map_err(io)?;
        f.write_all(bytes).map_err(io)?;
        f.sync_all().map_err(io)?;
    }
    fs::rename(&tmp, path).map_err(io)
}

/// Convert one save file; its old bytes are first copied into `backup` (made when needed).
/// `Ok(false)`: already this build's.
pub fn convert_file(path: &Path, backup: &Path) -> Result<bool, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    let Some(new) = convert_bytes(&bytes)? else { return Ok(false) };
    let name = path.file_name().ok_or("no file name")?;
    let bak = backup.join(name);
    fnv_install::guard_write(&bak, None).map_err(|e| e.to_string())?;
    fs::create_dir_all(backup).map_err(|e| format!("{}: {e}", backup.display()))?;
    if !bak.exists() {
        fs::write(&bak, &bytes).map_err(|e| format!("{}: {e}", bak.display()))?;
        if fs::read(&bak).map_err(|e| e.to_string())? != bytes {
            return Err(format!("the backup {} does not read back as the save", bak.display()));
        }
    }
    replace(path, &new).map_err(|e| e.to_string())?;
    if fs::read(path).map_err(|e| e.to_string())? != new {
        return Err("the converted save does not read back as written".into());
    }
    Ok(true)
}

/// Whether `p` is a save file or a rolling slot's previous file.
fn is_save_file(p: &Path) -> bool {
    let n = p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    n.ends_with(".nvfsave") || n.ends_with(".nvfsave.bak")
}

/// Convert every save in `dir` (not its subfolders); the old files go to `dir/`[`BACKUP_DIR`].
pub fn convert_dir(dir: &Path) -> Report {
    let mut r = Report::default();
    let Ok(rd) = fs::read_dir(dir) else { return r };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_save_file(p)).collect();
    files.sort();
    let backup = dir.join(BACKUP_DIR);
    for p in files {
        // Only the first bytes are read to tell an old save from a new one.
        let old = fs::File::open(&p).ok().and_then(|mut f| {
            let mut b = [0u8; 12];
            std::io::Read::read_exact(&mut f, &mut b).ok().map(|()| container_of(&b) == Some(OLD_CONTAINER))
        });
        if old != Some(true) {
            r.kept += 1;
            continue;
        }
        match convert_file(&p, &backup) {
            Ok(true) => r.converted.push(p),
            Ok(false) => r.kept += 1,
            Err(e) => r.failed.push((p, e)),
        }
    }
    r
}

/// `text` (an INI) with `[Settings]`'s `old` key renamed `new`; `None` when it has none.
/// A file that already has `new` keeps it and loses `old`.
fn rename_ini_key(text: &str, old: &str, new: &str) -> Option<String> {
    let mut section = String::new();
    let mut has_new = false;
    for l in text.lines() {
        let t = l.trim();
        if t.starts_with('[') && t.ends_with(']') {
            section = t[1..t.len() - 1].trim().to_ascii_lowercase();
        } else if section == "settings" && t.split('=').next().is_some_and(|k| k.trim().eq_ignore_ascii_case(new)) {
            has_new = true;
        }
    }
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    section.clear();
    for l in text.split_inclusive('\n') {
        let t = l.trim();
        if t.starts_with('[') && t.ends_with(']') {
            section = t[1..t.len() - 1].trim().to_ascii_lowercase();
        } else if section == "settings" {
            if let Some((k, v)) = l.split_once('=') {
                if k.trim().eq_ignore_ascii_case(old) {
                    changed = true;
                    if !has_new {
                        out.push_str(new);
                        out.push('=');
                        out.push_str(v);
                    }
                    continue;
                }
            }
        }
        out.push_str(l);
    }
    changed.then_some(out)
}

/// Convert an NVForever home (`root`, `fnv_install::EngineHome::root`) once: its saves (the
/// saves folder and the files at its root, such as a server's world to restore), its session
/// token's file name and its settings key. The old saves are kept in a backup folder, the old
/// settings file as `NVForever.ini.before-online-rename`.
pub fn migrate_home(root: &Path) -> Report {
    let mut r = convert_dir(&root.join("saves"));
    r.merge(convert_dir(root));
    let (old, new) = (root.join(OLD_TOKEN_FILE), root.join(NEW_TOKEN_FILE));
    if old.is_file() {
        if new.exists() {
            r.notes.push(format!("{} kept; {} is older and left as it is", new.display(), old.display()));
        } else {
            match fnv_install::guard_write(&new, None).map_err(|e| e.to_string()).and_then(|()| fs::rename(&old, &new).map_err(|e| e.to_string())) {
                Ok(()) => r.notes.push(format!("the session token is now in {}", new.display())),
                Err(e) => r.failed.push((old, e)),
            }
        }
    }
    let ini = root.join(fnv_install::CONFIG_FILE);
    if let Ok(text) = fs::read_to_string(&ini) {
        if let Some(new_text) = rename_ini_key(&text, OLD_LIVE_KEY, NEW_LIVE_KEY) {
            let mut bak = ini.as_os_str().to_os_string();
            bak.push(".before-online-rename");
            let bak = PathBuf::from(bak);
            let done = fnv_install::guard_write(&ini, None)
                .map_err(|e| e.to_string())
                .and_then(|()| if bak.exists() { Ok(()) } else { fs::write(&bak, &text).map_err(|e| e.to_string()) })
                .and_then(|()| fs::write(&ini, &new_text).map_err(|e| e.to_string()));
            match done {
                Ok(()) => r.notes.push(format!("{}: the setting {NEW_LIVE_KEY} keeps its value (the old file is {})", ini.display(), bak.display())),
                Err(e) => r.failed.push((ini, e)),
            }
        }
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EngineSnapshot, SaveHeader, SaveKind};
    use serde_json::json;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fnv-save-migrate-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A container 1 save as an older build wrote it, with fields no build knows at every
    /// level (the conversion must carry them over).
    fn old_save() -> (Value, Value, Vec<u8>) {
        let mut h = serde_json::to_value(SaveHeader::new(SaveKind::Manual)).unwrap();
        h["format"] = json!(OLD_HEADER_FORMAT);
        h[OLD_KEY] = json!([{"slot": 2, "name": "Boone", "level": 3, "future": [1, 2]}]);
        h["unknown_header_field"] = json!({"kept": true});
        let body = json!({
            "format": OLD_BODY_FORMAT,
            "game": {"format": "some game format", "instances": [], OLD_KEY: [{"slot": 2, "anything": {"deep": 1.25}}], "unknown_game_field": "x"},
            "engine": {"format": OLD_ENGINE_FORMAT, "third_person": true, "extra": {OLD_MAP_HEAD: "Interface/heads/a.dds", "other_hook": 7},
                       OLD_KEY: [{"slot": 2, "third_person": true, "distance": 150.0, "sneak": false, "always_run": false, "flashlight": true, "magazine": [5, 12], "new_view_field": 3}],
                       "unknown_engine_field": [null]},
            "unknown_body_field": 0.1
        });
        let mut b = MAGIC.to_vec();
        b.extend_from_slice(&OLD_CONTAINER.to_le_bytes());
        put(&mut b, &serde_json::to_vec(&h).unwrap());
        put(&mut b, b"png bytes");
        put(&mut b, &serde_json::to_vec(&body).unwrap());
        (h, body, b)
    }

    /// Old data → conversion → this build's reader → written again → read again: every field
    /// is kept, the old keys are gone, the players 2–4 read as such.
    #[test]
    fn an_old_save_converts_and_round_trips_with_unknown_fields() {
        let (h, body, bytes) = old_save();
        assert!(matches!(crate::decode(Path::new("old"), &bytes, true), Err(SaveError::Unmigrated(_))), "the reader refuses container 1");
        let new = convert_bytes(&bytes).unwrap().unwrap();
        let f = crate::decode(Path::new("new"), &new, true).unwrap();
        assert_eq!(f.header.format, HEADER_FORMAT);
        assert_eq!(f.header.online.len(), 1);
        assert_eq!(f.header.online[0].name, "Boone");
        assert_eq!(f.shot, b"png bytes");
        let nb: Value = serde_json::from_slice(&f.body).unwrap();
        // Every field kept, under its new key where it had the old one.
        let mut want = body.clone();
        want["format"] = json!(BODY_FORMAT);
        let g = want["game"].as_object_mut().unwrap();
        let v = g.remove(OLD_KEY).unwrap();
        g.insert(NEW_KEY.into(), v);
        let e = want["engine"].as_object_mut().unwrap();
        e.insert("format".into(), json!(ENGINE_FORMAT));
        let v = e.remove(OLD_KEY).unwrap();
        e.insert(NEW_KEY.into(), v);
        let x = e["extra"].as_object_mut().unwrap();
        let v = x.remove(OLD_MAP_HEAD).unwrap();
        x.insert(NEW_MAP_HEAD.into(), v);
        assert_eq!(nb, want);
        let nh: Value = serde_json::from_slice(blocks(&new).unwrap()[0]).unwrap();
        assert_eq!(nh["unknown_header_field"], h["unknown_header_field"]);
        assert_eq!(nh[NEW_KEY][0]["future"], json!([1, 2]));
        assert!(nh.get(OLD_KEY).is_none());
        // This build's types read the engine part with its online players, and write it again.
        let engine: EngineSnapshot = serde_json::from_value(nb["engine"].clone()).unwrap();
        assert_eq!(engine.format, ENGINE_FORMAT);
        assert_eq!(engine.online.len(), 1);
        assert_eq!(engine.online[0].magazine, Some((5, 12)));
        assert_eq!(engine.extra.get(NEW_MAP_HEAD), Some(&json!("Interface/heads/a.dds")));
        let d = dir("roundtrip");
        let p = d.join("again.nvfsave");
        crate::write(&p, &f.header, &f.shot, &f.body, false).unwrap();
        let again = crate::read(&p).unwrap();
        assert_eq!(again.header, f.header);
        assert_eq!(serde_json::from_slice::<Value>(&again.body).unwrap(), want);
        // Converting again changes nothing.
        assert_eq!(convert_bytes(&new).unwrap(), None);
        let _ = fs::remove_dir_all(&d);
    }

    /// A save holding both keys cannot be converted without dropping one: refused.
    #[test]
    fn both_keys_are_refused() {
        let mut body = old_save().1;
        body["game"][NEW_KEY] = json!([]);
        assert!(convert_body(&mut body).unwrap_err().contains("both"));
    }

    /// A folder: the old saves converted with their old files kept, the new ones left, a
    /// bad one named and left as it was; twice is the same as once.
    #[test]
    fn a_folder_converts_once_with_backups() {
        let d = dir("folder");
        let bytes = old_save().2;
        fs::write(d.join("a.nvfsave"), &bytes).unwrap();
        fs::write(d.join("quicksave.nvfsave.bak"), &bytes).unwrap();
        fs::write(d.join("notes.txt"), b"x").unwrap();
        let mut broken = bytes.clone();
        broken.truncate(40);
        fs::write(d.join("broken.nvfsave"), &broken).unwrap();
        let r = convert_dir(&d);
        assert_eq!(r.converted.len(), 2, "{r:?}");
        assert_eq!(r.failed.len(), 1);
        assert_eq!(fs::read(d.join(BACKUP_DIR).join("a.nvfsave")).unwrap(), bytes);
        assert_eq!(fs::read(d.join("broken.nvfsave")).unwrap(), broken);
        assert!(crate::read(&d.join("a.nvfsave")).is_ok());
        assert!(!d.join("a.nvfsave.tmp").exists());
        let r2 = convert_dir(&d);
        assert!(r2.converted.is_empty());
        let _ = fs::remove_dir_all(&d);
    }

    /// A home: the token's file renamed with its contents, the setting renamed with its value
    /// and the old INI kept; again changes nothing.
    #[test]
    fn a_home_converts_once() {
        let d = dir("home");
        fs::create_dir_all(d.join("saves")).unwrap();
        fs::write(d.join("saves").join("s.nvfsave"), old_save().2).unwrap();
        fs::write(d.join(OLD_TOKEN_FILE), "00ff00ff00ff00ff\n").unwrap();
        let ini = format!("; NVForever settings.\r\n[Game]\r\nPath=F:\\FNV\r\n\r\n[Settings]\r\ngrass=0\r\n{OLD_LIVE_KEY}=0\r\n");
        fs::write(d.join(fnv_install::CONFIG_FILE), &ini).unwrap();
        let r = migrate_home(&d);
        assert!(r.failed.is_empty(), "{r:?}");
        assert_eq!(r.converted.len(), 1);
        assert_eq!(fs::read_to_string(d.join(NEW_TOKEN_FILE)).unwrap(), "00ff00ff00ff00ff\n");
        assert!(!d.join(OLD_TOKEN_FILE).exists());
        let text = fs::read_to_string(d.join(fnv_install::CONFIG_FILE)).unwrap();
        assert_eq!(text, format!("; NVForever settings.\r\n[Game]\r\nPath=F:\\FNV\r\n\r\n[Settings]\r\ngrass=0\r\n{NEW_LIVE_KEY}=0\r\n"));
        assert!(d.join("NVForever.ini.before-online-rename").exists());
        assert!(migrate_home(&d).is_empty());
        let _ = fs::remove_dir_all(&d);
    }

    /// A key only under another section is not the setting.
    #[test]
    fn only_the_settings_key_is_renamed() {
        assert_eq!(rename_ini_key(&format!("[Other]\n{OLD_LIVE_KEY}=1\n"), OLD_LIVE_KEY, NEW_LIVE_KEY), None);
        assert_eq!(rename_ini_key(&format!("[Settings]\n{NEW_LIVE_KEY}=1\n{OLD_LIVE_KEY}=0\n"), OLD_LIVE_KEY, NEW_LIVE_KEY).as_deref(), Some(&*format!("[Settings]\n{NEW_LIVE_KEY}=1\n")));
    }
}
