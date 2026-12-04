//! A plugin's fingerprint: a SHA-256 of what its records say, leaving out their shown text
//! (docs/spec-notes/plugin-fingerprint.md). Two copies of a master that differ only in
//! language (their names, descriptions, dialogue lines and string settings) have the same
//! fingerprint; another patch, or a master edited anywhere else, has another one. The
//! online server compares the game's own masters by it (private fork,
//! docs/design/online-server.md §26.15), and `fnvtool masters fingerprint` prints it, by
//! record type (and by field, with `--fields`), so two installs can be compared from their
//! reports alone.
//!
//! What goes in, per record, in file order:
//! - the record's type, its flags without the compressed bit (how it is stored, not
//!   what it says) and its FormID;
//! - the type and label of the group it sits in (for a reference, its cell);
//! - every subrecord that is not shown text ([`is_text`]): its type, length and bytes,
//!   decompressed.
//!
//! Left out: the creation kit's bookkeeping in the record header (version control, form
//! version), the group headers' stamps, and of the `TES4` header everything but its
//! master list (its record count and author are bookkeeping or text).
//!
//! Records are hashed in runs of [`RUN`] on all threads; a type's digest is the SHA-256 of
//! its runs' digests in order, and the plugin's is the SHA-256 of the format's name, the
//! master list and every type's count and digest, by type.

use crate::raw::{record_flags, EsmError, GroupHeader, Record};
use crate::Plugin;
use fnv_util::sha256::{to_hex, Stream};
use rayon::prelude::*;
use std::collections::BTreeMap;

/// The format's name, hashed first: a change to what goes in changes every fingerprint.
pub const FORMAT: &str = "nvf-plugin-fingerprint-1";
/// Records a thread hashes at a time.
const RUN: usize = 4096;

/// Whether subrecord `sub` of a record of type `rec` is shown text: what a translation of
/// the game changes (docs/spec-notes/plugin-fingerprint.md lists them and why). `edid` is
/// the record's editor ID so far (a game setting whose ID starts with `s` holds text).
pub fn is_text(rec: &[u8; 4], sub: &[u8; 4], edid: &[u8]) -> bool {
    match sub {
        // A name, a description (a book's or a note's text too), an activation prompt.
        b"FULL" | b"DESC" | b"XATO" => true,
        b"DATA" => rec == b"GMST" && edid.first() == Some(&b's'),
        _ => matches!(
            (rec, sub),
            (b"INFO", b"NAM1" | b"NAM2" | b"NAM3" | b"RNAM")
                | (b"TERM", b"ITXT" | b"RNAM")
                | (b"MESG", b"ITXT")
                | (b"QUST", b"CNAM" | b"NNAM")
                | (b"NOTE", b"TNAM")
                | (b"DIAL", b"TDUM")
                | (b"REGN", b"RDMP")
                | (b"AVIF", b"ANAM")
        ),
    }
}

/// One record type's part of a fingerprint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeFp {
    pub sig: String,
    pub records: u64,
    pub sha256: String,
}

/// One field's part (`--fields`): every subrecord `field` of records of type `record`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldFp {
    pub record: String,
    pub field: String,
    /// Shown text, left out of the fingerprint (hashed here all the same, so a report says
    /// which text differs).
    pub text: bool,
    pub count: u64,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    pub sha256: String,
    pub records: u64,
    /// By type, in type order.
    pub types: Vec<TypeFp>,
    /// Text subrecords left out.
    pub text_fields: u64,
    /// By record type and field (only when asked for).
    pub fields: Vec<FieldFp>,
}

type Sig = [u8; 4];

#[derive(Default)]
struct Run {
    types: BTreeMap<Sig, (u64, Stream)>,
    fields: BTreeMap<(Sig, Sig), (bool, u64, u64, Stream)>,
    text: u64,
}

fn hash_record(r: &Record, group: Option<&GroupHeader>, fields: bool, run: &mut Run) -> Result<(), EsmError> {
    let sig = r.header.sig;
    let (n, h) = run.types.entry(sig).or_default();
    *n += 1;
    h.update(&sig);
    h.update(&(r.header.flags & !record_flags::COMPRESSED).to_le_bytes());
    h.update(&r.header.form_id.to_le_bytes());
    match group {
        Some(g) => {
            h.update(&g.group_type.to_le_bytes());
            h.update(&g.label);
        }
        None => h.update(&[0xFF; 8]),
    }
    let mut edid: Vec<u8> = Vec::new();
    let mut text = 0u64;
    let fmap = &mut run.fields;
    r.visit_subrecords(|sub, data| {
        if sub == b"EDID" && edid.is_empty() {
            edid = data.to_vec();
        }
        let t = is_text(&sig, sub, &edid);
        if t {
            text += 1;
        } else {
            h.update(sub);
            h.update(&(data.len() as u32).to_le_bytes());
            h.update(data);
        }
        if fields {
            let (is_t, c, b, fh) = fmap.entry((sig, *sub)).or_insert_with(|| (t, 0, 0, Stream::new()));
            *is_t = t;
            *c += 1;
            *b += data.len() as u64;
            fh.update(&(data.len() as u32).to_le_bytes());
            fh.update(data);
        }
    })?;
    run.text += text;
    Ok(())
}

fn tag(s: &Sig) -> String {
    fnv_util::tag_str(s)
}

/// `plugin`'s fingerprint (module notes); `fields`: also by field.
pub fn fingerprint(plugin: &Plugin, fields: bool) -> Result<Fingerprint, EsmError> {
    // Every record but the header, with the group it sits in.
    let mut records: Vec<(&Record, Option<&GroupHeader>)> = Vec::new();
    crate::raw::visit_records(&plugin.nodes, &mut |r, groups| {
        if &r.header.sig != b"TES4" {
            records.push((r, groups.last().copied()));
        }
    });
    let runs: Vec<Run> = records
        .par_chunks(RUN)
        .map(|chunk| {
            let mut run = Run::default();
            for (r, g) in chunk {
                hash_record(r, *g, fields, &mut run)?;
            }
            Ok(run)
        })
        .collect::<Result<_, EsmError>>()?;
    let mut types: BTreeMap<Sig, (u64, Stream)> = BTreeMap::new();
    let mut fmap: BTreeMap<(Sig, Sig), (bool, u64, u64, Stream)> = BTreeMap::new();
    let mut text_fields = 0;
    for run in runs {
        text_fields += run.text;
        for (sig, (n, h)) in run.types {
            let (tn, th) = types.entry(sig).or_default();
            *tn += n;
            th.update(&h.finish());
        }
        for (k, (t, c, b, h)) in run.fields {
            let e = fmap.entry(k).or_insert_with(|| (t, 0, 0, Stream::new()));
            e.1 += c;
            e.2 += b;
            e.3.update(&h.finish());
        }
    }
    let mut all = Stream::new();
    all.update(FORMAT.as_bytes());
    for m in &plugin.header.masters {
        all.update(m.name.to_lowercase().as_bytes());
        all.update(&[0]);
    }
    let types: Vec<TypeFp> = types
        .into_iter()
        .map(|(sig, (n, h))| {
            let d = h.finish();
            all.update(&sig);
            all.update(&n.to_le_bytes());
            all.update(&d);
            TypeFp { sig: tag(&sig), records: n, sha256: to_hex(&d) }
        })
        .collect();
    let fields = fmap
        .into_iter()
        .map(|((r, f), (text, count, bytes, h))| FieldFp { record: tag(&r), field: tag(&f), text, count, bytes, sha256: to_hex(&h.finish()) })
        .collect();
    Ok(Fingerprint { sha256: to_hex(&all.finish()), records: types.iter().map(|t| t.records).sum(), types, text_fields, fields })
}

/// What a language plugin (`<master>_lang.esp`) changes of its master ([`text_only`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextOnly {
    /// Its records.
    pub records: u64,
    /// Records that are not one of the master's (new forms, or forms of another plugin).
    pub not_the_masters: u64,
    /// Records of the master whose other fields it changes too, by type.
    pub other_fields: BTreeMap<String, u64>,
}

impl TextOnly {
    /// It changes nothing but shown text.
    pub fn is_text_only(&self) -> bool {
        self.not_the_masters == 0 && self.other_fields.is_empty()
    }
}

/// A record's digest without its group and its shown text (what [`fingerprint`] hashes of
/// it), its FormID given.
fn record_digest(r: &Record, form_id: u32) -> Result<[u8; 32], EsmError> {
    let mut h = Stream::new();
    h.update(&r.header.sig);
    h.update(&(r.header.flags & !record_flags::COMPRESSED).to_le_bytes());
    h.update(&form_id.to_le_bytes());
    let mut edid: Vec<u8> = Vec::new();
    r.visit_subrecords(|sub, data| {
        if sub == b"EDID" && edid.is_empty() {
            edid = data.to_vec();
        }
        if !is_text(&r.header.sig, sub, &edid) {
            h.update(sub);
            h.update(&(data.len() as u32).to_le_bytes());
            h.update(data);
        }
    })?;
    Ok(h.finish())
}

/// How `lang`, a language plugin of `master`, differs from it beyond shown text: each of its
/// records must be a record of `master` (its FormID read through `lang`'s master list) whose
/// other fields are the same bytes. FormIDs inside fields are compared as bytes, so a
/// plugin whose master list numbers the plugins otherwise than `master`'s own does not pass
/// (docs/spec-notes/plugin-fingerprint.md).
pub fn text_only(lang: &Plugin, master: &Plugin) -> Result<TextOnly, EsmError> {
    let ours = master.header.masters.len() as u32;
    let index_in_master = |i: u32| -> Option<u32> {
        let name = &lang.header.masters.get(i as usize)?.name;
        if name.eq_ignore_ascii_case(&master.name) {
            return Some(ours);
        }
        master.header.masters.iter().position(|m| m.name.eq_ignore_ascii_case(name)).map(|p| p as u32)
    };
    let mut out = TextOnly::default();
    let mut wanted: std::collections::HashMap<u32, (String, [u8; 32])> = std::collections::HashMap::new();
    let mut failed = None;
    crate::raw::visit_records(&lang.nodes, &mut |r, _| {
        if &r.header.sig == b"TES4" || failed.is_some() {
            return;
        }
        out.records += 1;
        let id = r.header.form_id;
        let Some(top) = index_in_master(id >> 24) else {
            out.not_the_masters += 1;
            return;
        };
        let mapped = (top << 24) | (id & 0x00FF_FFFF);
        match record_digest(r, mapped) {
            Ok(d) => {
                wanted.insert(mapped, (tag(&r.header.sig), d));
            }
            Err(e) => failed = Some(e),
        }
    });
    if let Some(e) = failed {
        return Err(e);
    }
    let mut seen = 0u64;
    crate::raw::visit_records(&master.nodes, &mut |r, _| {
        if failed.is_some() {
            return;
        }
        let Some((sig, d)) = wanted.remove(&r.header.form_id) else { return };
        seen += 1;
        match record_digest(r, r.header.form_id) {
            Ok(m) if m == d => {}
            Ok(_) => *out.other_fields.entry(sig).or_default() += 1,
            Err(e) => failed = Some(e),
        }
    });
    if let Some(e) = failed {
        return Err(e);
    }
    out.not_the_masters += wanted.len() as u64;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(sig: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut v = sig.to_vec();
        v.extend_from_slice(&(data.len() as u16).to_le_bytes());
        v.extend_from_slice(data);
        v
    }

    fn record(sig: &[u8; 4], form: u32, flags: u32, vc: u32, subs: &[Vec<u8>]) -> Vec<u8> {
        let payload: Vec<u8> = subs.concat();
        let mut v = sig.to_vec();
        v.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        v.extend_from_slice(&flags.to_le_bytes());
        v.extend_from_slice(&form.to_le_bytes());
        v.extend_from_slice(&vc.to_le_bytes());
        v.extend_from_slice(&15u16.to_le_bytes());
        v.extend_from_slice(&0u16.to_le_bytes());
        v.extend_from_slice(&payload);
        v
    }

    fn group(label: &[u8; 4], kind: i32, stamp: u16, children: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = children.concat();
        let mut v = b"GRUP".to_vec();
        v.extend_from_slice(&((24 + body.len()) as u32).to_le_bytes());
        v.extend_from_slice(label);
        v.extend_from_slice(&kind.to_le_bytes());
        v.extend_from_slice(&stamp.to_le_bytes());
        v.extend_from_slice(&[0; 6]);
        v.extend_from_slice(&body);
        v
    }

    /// A small master: a weapon with a name, a game setting of text and one of a number.
    fn master(name: &[u8], damage: u8, setting: &[u8], vc: u32, author: &[u8]) -> Vec<u8> {
        let header = record(b"TES4", 0, 1, 0, &[sub(b"HEDR", &[0; 12]), sub(b"CNAM", author)]);
        let weap = record(b"WEAP", 0x100, 0, vc, &[sub(b"EDID", b"Gun\0"), sub(b"FULL", name), sub(b"DATA", &[damage, 0, 0, 0])]);
        let text = record(b"GMST", 0x200, 0, vc, &[sub(b"EDID", b"sHello\0"), sub(b"DATA", setting)]);
        let number = record(b"GMST", 0x201, 0, vc, &[sub(b"EDID", b"iCount\0"), sub(b"DATA", &[3, 0, 0, 0])]);
        [header, group(b"WEAP", 0, 7, &[weap]), group(b"GMST", 0, 9, &[text, number])].concat()
    }

    fn fp(bytes: Vec<u8>) -> Fingerprint {
        fingerprint(&Plugin::parse(&bytes, "Test.esm".into()).unwrap(), true).unwrap()
    }

    #[test]
    fn another_language_has_the_same_fingerprint_and_another_value_another() {
        let english = fp(master(b"Gun\0", 10, b"Hello\0", 1, b"me\0"));
        let other = fp(master(b"Pistolet\0", 10, b"Privet\0", 9, b"someone\0"));
        assert_eq!(english.sha256, other.sha256, "text, bookkeeping and the author are left out");
        assert_eq!(english.text_fields, 2);
        let edited = fp(master(b"Gun\0", 11, b"Hello\0", 1, b"me\0"));
        assert_ne!(english.sha256, edited.sha256);
        let differs: Vec<&str> = english.types.iter().zip(&edited.types).filter(|(a, b)| a != b).map(|(a, _)| a.sig.as_str()).collect();
        assert_eq!(differs, ["WEAP"], "the report says which type differs");
        let field = |f: &Fingerprint, r: &str, s: &str| f.fields.iter().find(|x| x.record == r && x.field == s).cloned().unwrap();
        assert!(field(&english, "WEAP", "FULL").text && !field(&english, "WEAP", "DATA").text);
        assert_ne!(field(&english, "WEAP", "FULL").sha256, field(&other, "WEAP", "FULL").sha256, "text is hashed by field all the same");
        assert_ne!(field(&english, "WEAP", "DATA"), field(&edited, "WEAP", "DATA"));
    }

    #[test]
    fn a_number_setting_is_not_text() {
        assert!(is_text(b"GMST", b"DATA", b"sHello\0"));
        assert!(!is_text(b"GMST", b"DATA", b"iCount\0"));
        assert!(!is_text(b"NPC_", b"CNAM", b""), "CNAM is text only in a quest");
        assert!(is_text(b"QUST", b"CNAM", b""));
        assert!(!is_text(b"WEAP", b"DATA", b""));
    }

    #[test]
    fn a_record_moved_to_another_group_differs() {
        let header = record(b"TES4", 0, 1, 0, &[sub(b"HEDR", &[0; 12])]);
        let r = record(b"REFR", 0x300, 0, 0, &[sub(b"NAME", &[1, 0, 0, 0])]);
        let a = [header.clone(), group(&[1, 0, 0, 0], 9, 0, std::slice::from_ref(&r))].concat();
        let b = [header, group(&[2, 0, 0, 0], 9, 0, &[r])].concat();
        assert_ne!(fp(a).sha256, fp(b).sha256, "a reference in another cell");
    }

    #[test]
    fn a_compressed_record_is_its_bytes() {
        let header = record(b"TES4", 0, 1, 0, &[sub(b"HEDR", &[0; 12])]);
        let subs = sub(b"DATA", &[5, 6, 7, 8]);
        let plain = record(b"MISC", 0x400, 0, 0, std::slice::from_ref(&subs));
        let mut packed_payload = (subs.len() as u32).to_le_bytes().to_vec();
        packed_payload.extend_from_slice(&fnv_inflate::zlib_store(&subs));
        let mut packed = b"MISC".to_vec();
        packed.extend_from_slice(&(packed_payload.len() as u32).to_le_bytes());
        packed.extend_from_slice(&record_flags::COMPRESSED.to_le_bytes());
        packed.extend_from_slice(&0x400u32.to_le_bytes());
        packed.extend_from_slice(&[0; 8]);
        packed.extend_from_slice(&packed_payload);
        let a = [header.clone(), group(b"MISC", 0, 0, &[plain])].concat();
        let b = [header, group(b"MISC", 0, 0, &[packed])].concat();
        assert_eq!(fp(a).sha256, fp(b).sha256);
    }

    #[test]
    fn a_language_plugin_that_changes_only_text_passes() {
        let master_bytes = master(b"Gun ", 10, b"Hello ", 1, b"me ");
        let m = Plugin::parse(&master_bytes, "Test.esm".into()).unwrap();
        let lang_header = |masters: &[&[u8]]| {
            let mut subs = vec![sub(b"HEDR", &[0; 12])];
            for n in masters {
                subs.push(sub(b"MAST", n));
                subs.push(sub(b"DATA", &[0; 8]));
            }
            record(b"TES4", 0, 0, 0, &subs)
        };
        let weap = |name: &[u8], damage: u8, form: u32| record(b"WEAP", form, 0, 3, &[sub(b"EDID", b"Gun "), sub(b"FULL", name), sub(b"DATA", &[damage, 0, 0, 0])]);
        let lang = |damage: u8, form: u32| {
            let b = [lang_header(&[b"Test.esm "]), group(b"WEAP", 0, 1, &[weap(b"Pistolet ", damage, form)])].concat();
            text_only(&Plugin::parse(&b, "Test_lang.esp".into()).unwrap(), &m).unwrap()
        };
        let ok = lang(10, 0x100);
        assert!(ok.is_text_only(), "{ok:?}");
        assert_eq!(ok.records, 1);
        let changed = lang(99, 0x100);
        assert_eq!(changed.other_fields.get("WEAP"), Some(&1));
        assert!(!changed.is_text_only());
        let new = lang(10, 0x0100_0999);
        assert_eq!(new.not_the_masters, 1, "a form of its own");
    }
}
