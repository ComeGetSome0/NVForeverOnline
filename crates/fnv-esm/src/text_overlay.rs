//! A localized install's text laid over other plugins' records
//! (docs/spec-notes/plugin-fingerprint.md, "Language plugins"; private fork,
//! docs/design/online-server.md §26.287).
//!
//! A localized install keeps the English masters and puts its text in one more plugin a
//! master, `<master>_lang.esp`. Loaded as a plugin it wins with whole records, and most of
//! them change more than text (an NPC's AI data, a line's previous line) and undo what the
//! plugins before it changed. An online server's players must all load the server's records,
//! so a player's game takes from its language plugins the shown text alone ([`overlay`]):
//! the records stay the server's, byte for byte but for their text, and the language plugin
//! is not in the load order.
//!
//! - **What is replaced**: a text field ([`is_shown`]) whose bytes are the master's own. The
//!   master's text and the language plugin's are paired field by field (the n-th `ITXT` of a
//!   terminal with the n-th), where the two records hold as many of that field; so a mod's
//!   record that kept the master's name is translated, and one with a name of its own keeps
//!   it.
//! - **String settings of the language plugin's own** (`GMST`, the menus' words, which the
//!   English masters do not define) are added to the first plugin under free FormIDs, unless
//!   a plugin defines the setting already. Its other new records are left out.

use crate::fingerprint::is_text;
use crate::plugin::Plugin;
use crate::raw::{record_flags, write_subrecords, Group, GroupHeader, Node, Record, RecordHeader, Subrecord};
use bytes::Bytes;
use std::collections::{HashMap, HashSet};

/// The first FormID tried for an added setting: past every one the game's masters use.
const ADDED_FROM: u32 = 0x00FF_0000;

/// What [`overlay`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overlay {
    /// The language plugins whose master is loaded, by name.
    pub languages: Vec<String>,
    /// Records given text, and their fields.
    pub records: u64,
    pub fields: u64,
    /// Text fields left as they were: a plugin's own words where the master's stood.
    pub own_words: u64,
    /// String settings added.
    pub settings: u64,
    /// Records of a language plugin not used: of another type than the master's, not in its
    /// master, or not readable.
    pub skipped: u64,
}

/// Whether subrecord `sub` of a record of type `rec` is text the game shows: the
/// fingerprint's ([`is_text`]), and the names a translation was seen to change besides
/// [observed: the Steam install's Russian language plugins, 2026-12-28]: a weapon's VATS
/// attack, an ammunition's short name and abbreviation, a body part, a perk's button. Apart
/// from the fingerprint's list, which both sides of a server hash by and must not change.
pub fn is_shown(rec: &[u8; 4], sub: &[u8; 4], edid: &[u8]) -> bool {
    is_text(rec, sub, edid) || matches!((rec, sub), (b"WEAP", b"VANM") | (b"AMMO", b"ONAM" | b"QNAM") | (b"BPTD", b"BPTN") | (b"PERK", b"EPF2"))
}

/// One text field of a master and its translation.
struct Pair {
    sig: [u8; 4],
    /// Which one of its kind in the record.
    nth: usize,
    from: Vec<u8>,
    to: Vec<u8>,
}

/// Lay the text of `langs` (`<master>_lang.esp`, each named so) over `plugins`, a load order
/// (module notes). A language plugin whose master is not among them does nothing.
pub fn overlay(plugins: &mut [Plugin], langs: &[Plugin]) -> Overlay {
    let mut out = Overlay::default();
    let names: Vec<String> = plugins.iter().map(|p| p.name.to_ascii_lowercase()).collect();
    let position = |name: &str| names.iter().position(|n| *n == name.to_ascii_lowercase());
    let mut pairs: HashMap<u32, Vec<Pair>> = HashMap::new();
    let mut settings: Vec<Record> = Vec::new();
    for lang in langs {
        let low = lang.name.to_ascii_lowercase();
        let Some(master) = low.strip_suffix("_lang.esp").and_then(|stem| position(&format!("{stem}.esm"))) else { continue };
        out.languages.push(lang.name.clone());
        // Its records by load-order FormID; its own new ones are its string settings.
        let map: Vec<Option<usize>> = lang.header.masters.iter().map(|m| position(&m.name)).collect();
        let mut wanted: HashMap<u32, &Record> = HashMap::new();
        crate::raw::visit_records(&lang.nodes[1..], &mut |r, _| match map.get((r.header.form_id >> 24) as usize) {
            Some(Some(at)) => {
                wanted.entry(global(*at, r.header.form_id)).or_insert(r);
            }
            None if &r.header.sig == b"GMST" => settings.push(r.clone()),
            _ => out.skipped += 1,
        });
        let own: Vec<Option<usize>> = plugins[master].header.masters.iter().map(|m| position(&m.name)).collect();
        crate::raw::visit_records(&plugins[master].nodes[1..], &mut |r, _| {
            let Some(id) = global_in(&own, master, r.header.form_id) else { return };
            let Some(l) = wanted.remove(&id) else { return };
            match (l.header.sig == r.header.sig).then(|| pair(r, l)).flatten() {
                Some(p) if p.is_empty() => {}
                Some(p) => pairs.entry(id).or_default().extend(p),
                None => out.skipped += 1,
            }
        });
        out.skipped += wanted.len() as u64;
    }
    if !pairs.is_empty() {
        for (at, plugin) in plugins.iter_mut().enumerate() {
            let own: Vec<Option<usize>> = plugin.header.masters.iter().map(|m| position(&m.name)).collect();
            each_record(&mut plugin.nodes[1..], &mut |r| {
                let Some(pairs) = global_in(&own, at, r.header.form_id).and_then(|id| pairs.get(&id)) else { return };
                let (put, kept) = translate(r, pairs);
                out.records += u64::from(put > 0);
                out.fields += put;
                out.own_words += kept;
            });
        }
    }
    out.settings = add_settings(plugins, settings);
    out
}

fn global(at: usize, id: u32) -> u32 {
    ((at as u32) << 24) | (id & 0x00FF_FFFF)
}

/// FormID `id` of the plugin at `at`, whose masters are at `masters`, in the load order: an
/// index past its masters is the plugin itself (`LoadOrder::to_global`); `None` for one of a
/// master that is not loaded.
fn global_in(masters: &[Option<usize>], at: usize, id: u32) -> Option<u32> {
    masters.get((id >> 24) as usize).copied().unwrap_or(Some(at)).map(|p| global(p, id))
}

fn each_record(nodes: &mut [Node], f: &mut impl FnMut(&mut Record)) {
    for n in nodes {
        match n {
            Node::Record(r) => f(r),
            Node::Group(g) => each_record(&mut g.children, f),
        }
    }
}

fn edid(subs: &[Subrecord]) -> &[u8] {
    subs.iter().find(|s| &s.sig == b"EDID").map_or(&[], |s| &s.data)
}

/// The text fields of `subs`: each one's place in it, its type, and which of its kind it is.
fn texts(rec: &[u8; 4], subs: &[Subrecord]) -> Vec<(usize, [u8; 4], usize)> {
    let id = edid(subs);
    let mut seen: Vec<([u8; 4], usize)> = Vec::new();
    let mut out = Vec::new();
    for (i, s) in subs.iter().enumerate().filter(|(_, s)| is_shown(rec, &s.sig, id)) {
        let nth = match seen.iter_mut().find(|(sig, _)| *sig == s.sig) {
            Some((_, n)) => {
                *n += 1;
                *n
            }
            None => {
                seen.push((s.sig, 0));
                0
            }
        };
        out.push((i, s.sig, nth));
    }
    out
}

/// The text of master record `master` that `lang` changes; `None`: one cannot be read.
fn pair(master: &Record, lang: &Record) -> Option<Vec<Pair>> {
    let (a, b) = (master.subrecords().ok()?, lang.subrecords().ok()?);
    let (x, y) = (texts(&master.header.sig, &a), texts(&master.header.sig, &b));
    let many = |l: &[(usize, [u8; 4], usize)], sig: &[u8; 4]| l.iter().filter(|t| t.1 == *sig).count();
    let mut out = Vec::new();
    for &(i, sig, nth) in &x {
        if many(&x, &sig) != many(&y, &sig) {
            continue;
        }
        let Some(&(j, ..)) = y.iter().find(|t| t.1 == sig && t.2 == nth) else { continue };
        if a[i].data != b[j].data {
            out.push(Pair { sig, nth, from: a[i].data.clone(), to: b[j].data.clone() });
        }
    }
    Some(out)
}

/// Put the translations of `pairs` in `r` where it holds the master's words: how many
/// fields took one, and how many had words of their own there.
fn translate(r: &mut Record, pairs: &[Pair]) -> (u64, u64) {
    let Ok(mut subs) = r.subrecords() else { return (0, 0) };
    let (mut put, mut own) = (0, 0);
    for (i, sig, nth) in texts(&r.header.sig, &subs) {
        let of_it = || pairs.iter().filter(|p| p.sig == sig);
        // The same field's first: two lines of the same words may be translated apart.
        let same = |p: &&Pair| p.from == subs[i].data;
        match of_it().filter(|p| p.nth == nth).find(same).or_else(|| of_it().find(same)) {
            Some(p) => {
                subs[i].data = p.to.clone();
                put += 1;
            }
            None => own += u64::from(of_it().any(|p| p.nth == nth)),
        }
    }
    if put > 0 {
        r.raw = Bytes::from(write_subrecords(&subs));
        r.header.data_size = r.raw.len() as u32;
        r.header.flags &= !record_flags::COMPRESSED;
    }
    (put, own)
}

/// Add the string settings `new` that no plugin defines to the first plugin (module notes);
/// how many.
fn add_settings(plugins: &mut [Plugin], new: Vec<Record>) -> u64 {
    if new.is_empty() || plugins.is_empty() {
        return 0;
    }
    let name = |r: &Record| -> Option<String> {
        let subs = r.subrecords().ok()?;
        let id = edid(&subs);
        let id = &id[..id.iter().position(|&b| b == 0).unwrap_or(id.len())];
        (id.first().is_some_and(|c| c.eq_ignore_ascii_case(&b's'))).then(|| String::from_utf8_lossy(id).to_ascii_lowercase())
    };
    let mut defined: HashSet<String> = HashSet::new();
    let mut used: HashSet<u32> = HashSet::new();
    for (i, p) in plugins.iter().enumerate() {
        crate::raw::visit_records(&p.nodes[1..], &mut |r, _| {
            if i == 0 && r.header.form_id & 0x00FF_FFFF >= ADDED_FROM {
                used.insert(r.header.form_id & 0x00FF_FFFF);
            }
            if &r.header.sig == b"GMST" {
                defined.extend(name(r));
            }
        });
    }
    let top = (plugins[0].header.masters.len() as u32) << 24;
    let mut free = (ADDED_FROM..=0x00FF_FFFF).filter(|id| !used.contains(id));
    let mut children = Vec::new();
    for r in new {
        let Some(n) = name(&r).filter(|n| !defined.contains(n)) else { continue };
        let Some(id) = free.next() else { break };
        defined.insert(n);
        children.push(Node::Record(Record { header: RecordHeader { form_id: top | id, ..r.header }, ..r }));
    }
    let added = children.len() as u64;
    if added > 0 {
        let size = children.iter().map(|n| if let Node::Record(r) = n { 24 + r.raw.len() } else { 0 }).sum::<usize>() as u32 + 24;
        let header = GroupHeader { size, label: *b"GMST", group_type: 0, stamp: 0, unknown1: 0, version: 0, unknown2: 0 };
        plugins[0].nodes.push(Node::Group(Group { header, children, offset: 0 }));
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LoadOrder;

    fn sub(sig: &[u8; 4], data: &[u8]) -> Subrecord {
        Subrecord { sig: *sig, data: data.to_vec(), extended: false }
    }

    fn z(s: &str) -> Vec<u8> {
        [s.as_bytes(), b"\0"].concat()
    }

    fn record(sig: &[u8; 4], id: u32, subs: &[Subrecord]) -> Vec<u8> {
        let p = write_subrecords(subs);
        let mut v = sig.to_vec();
        for n in [p.len() as u32, 0, id, 0, 15] {
            v.extend_from_slice(&n.to_le_bytes());
        }
        v.extend_from_slice(&p);
        v
    }

    fn plugin(name: &str, masters: &[&str], records: &[Vec<u8>]) -> Plugin {
        let mut head = vec![sub(b"HEDR", &[0; 12])];
        head.extend(masters.iter().map(|m| sub(b"MAST", &z(m))));
        let data = [record(b"TES4", 0, &head), records.concat()].concat();
        Plugin::parse(&data, name.into()).unwrap()
    }

    fn weapon(id: u32, name: &str, damage: u8) -> Vec<u8> {
        record(b"WEAP", id, &[sub(b"EDID", &z("Gun")), sub(b"FULL", &z(name)), sub(b"DATA", &[damage])])
    }

    fn field(lo: &LoadOrder, id: u32, sig: &[u8; 4]) -> Vec<Vec<u8>> {
        lo.winner(id).unwrap().1.subrecords().unwrap().into_iter().filter(|s| &s.sig == sig).map(|s| s.data).collect()
    }

    #[test]
    fn only_the_text_comes_from_a_language_plugin() {
        let mut order = vec![
            plugin("FalloutNV.esm", &[], &[weapon(0x100, "Pistol", 5), weapon(0x101, "Rifle", 6), weapon(0x102, "Knife", 7)]),
            // A mod that made the first stronger, and named the second itself.
            plugin("Mod.esp", &["FalloutNV.esm"], &[weapon(0x100, "Pistol", 50), weapon(0x101, "Old Betsy", 6)]),
        ];
        // The language plugin changes the damage too: that is not taken.
        let lang = plugin("falloutnv_LANG.esp", &["FalloutNV.esm"], &[weapon(0x100, "ru-pistol", 1), weapon(0x101, "ru-rifle", 1), weapon(0x102, "ru-knife", 1)]);
        let did = overlay(&mut order, &[lang]);
        assert_eq!((did.records, did.fields, did.own_words, did.skipped), (4, 4, 1, 0), "{did:?}");
        let lo = LoadOrder::new(&order).unwrap();
        assert_eq!((field(&lo, 0x100, b"FULL"), field(&lo, 0x100, b"DATA")), (vec![z("ru-pistol")], vec![vec![50]]));
        assert_eq!(field(&lo, 0x101, b"FULL"), vec![z("Old Betsy")], "the mod's own name stays");
        assert_eq!((field(&lo, 0x102, b"FULL"), field(&lo, 0x102, b"DATA")), (vec![z("ru-knife")], vec![vec![7]]));
    }

    #[test]
    fn an_add_ons_text_is_found_by_its_own_numbers() {
        let mut order = vec![
            plugin("FalloutNV.esm", &[], &[weapon(0x100, "Pistol", 5)]),
            plugin("Other.esm", &["FalloutNV.esm"], &[]),
            plugin("DeadMoney.esm", &["FalloutNV.esm"], &[weapon(0x0100_0100, "Spear", 9)]),
        ];
        let langs = [
            plugin("DeadMoney_lang.esp", &["FalloutNV.esm", "DeadMoney.esm"], &[weapon(0x0100_0100, "ru-spear", 9)]),
            plugin("HonestHearts_lang.esp", &["FalloutNV.esm", "HonestHearts.esm"], &[weapon(0x100, "not loaded", 9)]),
        ];
        let did = overlay(&mut order, &langs);
        assert_eq!((did.languages, did.fields), (vec!["DeadMoney_lang.esp".to_string()], 1));
        let lo = LoadOrder::new(&order).unwrap();
        assert_eq!(field(&lo, 0x0200_0100, b"FULL"), vec![z("ru-spear")]);
        assert_eq!(field(&lo, 0x100, b"FULL"), vec![z("Pistol")]);
    }

    #[test]
    fn lines_are_paired_one_by_one() {
        let menu = |items: &[&str]| record(b"TERM", 0x200, &items.iter().map(|i| sub(b"ITXT", &z(i))).collect::<Vec<_>>());
        let mut order = vec![plugin("FalloutNV.esm", &[], &[menu(&["More", "Back", "More"])]), plugin("Mod.esp", &["FalloutNV.esm"], &[menu(&["New", "Back"])])];
        overlay(&mut order, &[plugin("FalloutNV_lang.esp", &["FalloutNV.esm"], &[menu(&["ru-a", "ru-back", "ru-b"])])]);
        let lo = LoadOrder::new(&order[..1]).unwrap();
        assert_eq!(field(&lo, 0x200, b"ITXT"), vec![z("ru-a"), z("ru-back"), z("ru-b")]);
        let lo = LoadOrder::new(&order).unwrap();
        assert_eq!(field(&lo, 0x200, b"ITXT"), vec![z("New"), z("ru-back")]);
        // Another number of them: whose is whose is not known.
        let mut order = vec![plugin("FalloutNV.esm", &[], &[menu(&["More", "Back"])])];
        let did = overlay(&mut order, &[plugin("FalloutNV_lang.esp", &["FalloutNV.esm"], &[menu(&["ru-more"])])]);
        assert_eq!(did.fields, 0);
    }

    #[test]
    fn a_language_plugins_own_string_settings_are_added() {
        let setting = |id: u32, name: &str, v: &str| record(b"GMST", id, &[sub(b"EDID", &z(name)), sub(b"DATA", &z(v))]);
        let mut order = vec![plugin("FalloutNV.esm", &[], &[setting(0x10, "sOk", "OK"), weapon(0x100, "Pistol", 5)]), plugin("Mod.esp", &["FalloutNV.esm"], &[setting(0x0100_0001, "sBack", "Leave")])];
        // Its own 0x100 is not the master's weapon.
        let own = [setting(0x10, "sOk", "ru-ok"), setting(0x0100_0100, "sNew", "ru-new"), setting(0x0100_0101, "SBACK", "ru-back"), setting(0x0100_0102, "fSpeed", "xxx")];
        let did = overlay(&mut order, &[plugin("FalloutNV_lang.esp", &["FalloutNV.esm"], &own)]);
        assert_eq!((did.fields, did.settings), (1, 1));
        let lo = LoadOrder::new(&order).unwrap();
        assert_eq!(field(&lo, 0x10, b"DATA"), vec![z("ru-ok")]);
        assert_eq!(field(&lo, 0x100, b"FULL"), vec![z("Pistol")]);
        assert_eq!(field(&lo, ADDED_FROM, b"DATA"), vec![z("ru-new")]);
        assert_eq!(field(&lo, 0x0100_0001, b"DATA"), vec![z("Leave")]);
        // The plugin still writes and reads back.
        assert_eq!(Plugin::parse(&order[0].to_bytes(), "FalloutNV.esm".into()).unwrap().nodes.len(), order[0].nodes.len());
    }
}
