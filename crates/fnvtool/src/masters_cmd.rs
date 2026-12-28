//! `fnvtool masters fingerprint`: the game's masters' fingerprints, as text, for comparing
//! two installs from their reports (docs/spec-notes/plugin-fingerprint.md; the online
//! server compares masters by them), and what a player takes of its language plugins
//! (`fnvtool masters text`). The reports hold counts and hashes only, none of the game's data.

use clap::Subcommand;
use fnv_esm::fingerprint::{self, Fingerprint};
use fnv_esm::Plugin;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Subcommand)]
pub enum MastersCmd {
    /// Each master's fingerprint (what its records say, leaving out shown text: names,
    /// descriptions, dialogue lines, string settings), by record type, and for each
    /// language plugin (`<master>_lang.esp`) whether it changes only text. Text, not JSON:
    /// a report to send and compare.
    Fingerprint {
        /// The game's folder or its Data folder.
        #[arg(long)]
        data: PathBuf,
        /// Also by field of each record type (text fields marked, and hashed as well).
        #[arg(long)]
        fields: bool,
        /// The plugins (default: the game's masters in Data and their language plugins).
        names: Vec<String>,
    },
    /// What an online server's player takes of this install's language plugins
    /// (`<master>_lang.esp`): their shown text laid over the masters and the plugins named
    /// (`fnv_esm::text_overlay`), counted, and whether anything but text changed. Counts
    /// only, none of the game's data.
    Text {
        /// The game's folder or its Data folder.
        #[arg(long)]
        data: PathBuf,
        /// Plugins loaded after the masters.
        names: Vec<String>,
    },
    /// The game's own archives' fingerprints (what their files hold, by path, leaving out
    /// voices, menus, fonts, interface pictures, music and videos: what a translation
    /// changes), by top folder. An online server compares them; a report to send and
    /// compare, counts and hashes only.
    Archives {
        /// The game's folder or its Data folder.
        #[arg(long)]
        data: PathBuf,
        /// The archives (default: the game's own archives in Data).
        names: Vec<String>,
    },
}

pub fn main(cmd: MastersCmd) -> ExitCode {
    let lines = match cmd {
        MastersCmd::Fingerprint { data, fields, names } => report(&data, fields, &names),
        MastersCmd::Text { data, names } => text_report(&data, &names),
        MastersCmd::Archives { data, names } => archives_report(&data, &names),
    };
    match lines {
        Ok(lines) => {
            for l in lines {
                println!("{l}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

/// The Data folder of `data`, the game's folder or that folder itself.
fn data_dir(data: &Path) -> PathBuf {
    if data.join("Data").is_dir() && !data.join("FalloutNV.esm").is_file() {
        data.join("Data")
    } else {
        data.to_path_buf()
    }
}

/// `plugin`'s records' digests but for their shown text, one a record in file order.
fn without_text(plugin: &Plugin) -> anyhow::Result<Vec<[u8; 32]>> {
    use fnv_esm::{raw, text_overlay};
    let mut out = Vec::new();
    let mut failed = None;
    raw::visit_records(&plugin.nodes, &mut |r, _| {
        let mut h = fnv_util::sha256::Stream::new();
        h.update(&r.header.sig);
        h.update(&(r.header.flags & !raw::record_flags::COMPRESSED).to_le_bytes());
        h.update(&r.header.form_id.to_le_bytes());
        let mut edid: Vec<u8> = Vec::new();
        let read = r.visit_subrecords(|sub, d| {
            if sub == b"EDID" && edid.is_empty() {
                edid = d.to_vec();
            }
            h.update(sub);
            if !text_overlay::is_shown(&r.header.sig, sub, &edid) {
                h.update(&(d.len() as u32).to_le_bytes());
                h.update(d);
            }
        });
        if let Err(e) = read {
            failed = Some(e);
        }
        out.push(h.finish());
    });
    failed.map_or(Ok(out), |e| Err(e.into()))
}

fn text_report(data: &Path, names: &[String]) -> anyhow::Result<Vec<String>> {
    let dir = data_dir(data);
    let open = |name: &String| -> anyhow::Result<Option<Plugin>> {
        let Some(path) = find(&dir, name) else { return Ok(None) };
        let mut p = Plugin::open(path)?;
        p.name = name.clone();
        Ok(Some(p))
    };
    let (mut plugins, mut langs) = (Vec::new(), Vec::new());
    for m in masters() {
        if let Some(p) = open(&m)? {
            plugins.push(p);
            langs.extend(open(&lang_of(&m))?);
        }
    }
    for n in names {
        plugins.push(open(n)?.ok_or_else(|| anyhow::anyhow!("{n} is not in Data"))?);
    }
    let before = plugins.iter().map(without_text).collect::<anyhow::Result<Vec<_>>>()?;
    let started = std::time::Instant::now();
    let did = fnv_esm::text_overlay::overlay(&mut plugins, &langs);
    let seconds = started.elapsed().as_secs_f64();
    let after = plugins.iter().map(without_text).collect::<anyhow::Result<Vec<_>>>()?;
    // The settings added stand after everything the first plugin had.
    let same = before.iter().zip(&after).enumerate().all(|(i, (b, a))| a.starts_with(b) && a.len() == b.len() + if i == 0 { did.settings as usize } else { 0 });
    let page = fnv_esm::text_guess::guess(&langs).code_page;
    eprintln!("laid over in {seconds:.2} s");
    Ok(vec![
        format!("Text of {} over {} plugins", if did.languages.is_empty() { "no language plugin".into() } else { did.languages.join(", ") }, plugins.len()),
        format!("  {} fields of {} records, {} string settings added", did.fields, did.records, did.settings),
        format!("  {} fields with a plugin's own words kept, {} records not used", did.own_words, did.skipped),
        format!("  code page {}", page.map_or("not told by the text".into(), |p| p.to_string())),
        format!("  anything but text changed: {}", if same { "no" } else { "YES" }),
    ])
}

/// Whether `name` is one of the game's own archives: `Fallout - <part>.bsa`, `Update.bsa`, or
/// a master's `<master> - <part>.bsa` [observed: the Steam install's Data folder].
fn official_archive(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    let Some(stem) = low.strip_suffix(".bsa") else { return false };
    stem == "update" || stem.split_once(" - ").is_some_and(|(owner, _)| owner == "fallout" || masters().iter().any(|m| m.to_ascii_lowercase().strip_suffix(".esm") == Some(owner)))
}

fn archives_report(data: &Path, names: &[String]) -> anyhow::Result<Vec<String>> {
    use fnv_bsa::fingerprint;
    let dir = data_dir(data);
    let mut out = vec![
        format!("NVForever archive fingerprints ({})", fingerprint::FORMAT),
        format!("Counts and hashes only, none of the game's data. Left out: {}.", fingerprint::OWN_FOLDERS.join(", ")),
    ];
    let mut names: Vec<String> = if names.is_empty() {
        std::fs::read_dir(&dir)?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| official_archive(n)).collect()
    } else {
        names.to_vec()
    };
    names.sort_by_key(|n| n.to_ascii_lowercase());
    for name in &names {
        out.push(String::new());
        out.push(name.clone());
        let Some(path) = find(&dir, name) else {
            out.push("  not in Data".into());
            continue;
        };
        let started = std::time::Instant::now();
        let fp = fingerprint::fingerprint(&path, fingerprint::counted)?;
        eprintln!("{name}: {:.2} s", started.elapsed().as_secs_f64());
        out.push(file_line(&path)?);
        out.push(format!("  fingerprint {} ({} files counted)", fp.sha256, fp.files));
        for f in &fp.folders {
            out.push(format!("    {:<10} {:>7}  {}", f.name, f.files, &f.sha256[..16]));
        }
    }
    Ok(out)
}

/// `name` in `dir`, whatever its case on disk.
fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.is_file() {
        return Some(exact);
    }
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(name)))
}

/// The masters' names: `FalloutNV.esm` and the add-ons.
fn masters() -> Vec<String> {
    std::iter::once("FalloutNV.esm").chain(fnv_install::ADDON_MASTERS).map(str::to_string).collect()
}

fn lang_of(master: &str) -> String {
    format!("{}_lang.esp", master.trim_end_matches(|c: char| c != '.').trim_end_matches('.'))
}

fn file_line(path: &Path) -> anyhow::Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = fnv_util::sha256::Stream::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut size = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        size += n as u64;
    }
    Ok(format!("  file        {size} bytes, SHA-256 {}", fnv_util::sha256::to_hex(&h.finish())))
}

fn fingerprint_lines(fp: &Fingerprint, fields: bool, out: &mut Vec<String>) {
    out.push(format!("  fingerprint {} ({} records, {} text fields left out)", fp.sha256, fp.records, fp.text_fields));
    out.push("  by type (records, fingerprint):".into());
    for t in &fp.types {
        out.push(format!("    {:<4} {:>8}  {}", t.sig, t.records, &t.sha256[..16]));
        if fields {
            for f in fp.fields.iter().filter(|f| f.record == t.sig) {
                out.push(format!("         {:<4} {:>8} x {:>10} bytes  {}{}", f.field, f.count, f.bytes, &f.sha256[..16], if f.text { "  (text, left out)" } else { "" }));
            }
        }
    }
}

fn report(data: &Path, fields: bool, names: &[String]) -> anyhow::Result<Vec<String>> {
    let dir = data_dir(data);
    let mut out = vec![
        format!("NVForever plugin fingerprints ({})", fingerprint::FORMAT),
        "Counts and hashes only, none of the game's data: two installs with the same fingerprints load the same records but for their text.".into(),
    ];
    let names: Vec<String> = if names.is_empty() {
        masters().into_iter().flat_map(|m| [lang_of(&m), m]).filter(|n| find(&dir, n).is_some()).collect()
    } else {
        names.to_vec()
    };
    // Each master once, its language plugin checked against it.
    let is_lang = |n: &str| n.to_ascii_lowercase().ends_with("_lang.esp");
    let mut missing = Vec::new();
    for name in names.iter().filter(|n| !is_lang(n)) {
        let Some(path) = find(&dir, name) else {
            missing.push(name.clone());
            continue;
        };
        let started = std::time::Instant::now();
        let mut p = Plugin::open(&path)?;
        p.name = name.clone();
        let fp = fingerprint::fingerprint(&p, fields)?;
        eprintln!("{name}: {:.2} s", started.elapsed().as_secs_f64());
        out.push(String::new());
        out.push(name.clone());
        out.push(file_line(&path)?);
        fingerprint_lines(&fp, fields, &mut out);
        let lang = lang_of(name);
        if names.iter().any(|n| n.eq_ignore_ascii_case(&lang)) {
            if let Some(lpath) = find(&dir, &lang) {
                out.push(String::new());
                out.push(format!("{lang} (language plugin of {name})"));
                out.push(file_line(&lpath)?);
                let l = Plugin::open(&lpath)?;
                let t = fingerprint::text_only(&l, &p)?;
                if t.is_text_only() {
                    out.push(format!("  text only: yes ({} records, each one of {name}'s, the same but for its text)", t.records));
                } else {
                    out.push(format!("  text only: NO ({} records; {} not {name}'s)", t.records, t.not_the_masters));
                    for (sig, n) in &t.other_fields {
                        out.push(format!("    {sig:<4} {n:>8} records with other fields changed too"));
                    }
                }
            }
        }
    }
    for name in names.iter().filter(|n| is_lang(n)) {
        let master_known = names.iter().any(|m| !is_lang(m) && lang_of(m).eq_ignore_ascii_case(name));
        if !master_known {
            out.push(String::new());
            out.push(format!("{name}: not checked (its master is not in the list)"));
        }
    }
    for m in missing {
        out.push(String::new());
        out.push(format!("{m}: not in {}", dir.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_masters_language_plugin_is_named_after_it() {
        assert_eq!(lang_of("FalloutNV.esm"), "FalloutNV_lang.esp");
        assert_eq!(lang_of("DeadMoney.esm"), "DeadMoney_lang.esp");
        assert_eq!(masters().len(), 10);
    }

    #[test]
    fn the_games_own_archives_are_known_by_name() {
        assert!(official_archive("Fallout - Meshes.bsa"));
        assert!(official_archive("DeadMoney - Main.bsa"));
        assert!(official_archive("update.bsa"));
        assert!(!official_archive("NewVegasAdditions - Main.bsa"));
        assert!(!official_archive("Fallout.esm"));
    }
}
