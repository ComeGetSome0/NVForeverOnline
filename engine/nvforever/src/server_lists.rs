//! An online server's list files (docs/design/online-server.md §26.166): the keep list
//! (`keep-quests`), the personal quests (`personal-quests`), the spawn points
//! (`spawn-points`), the first-join point (`first-join`), the starting kit (`start-kit`)
//! and the safe zones (`safe-zones`). A `.toml` file is TOML, one key a file holding an
//! array; any other is the older text file, one entry a line, `#` for comments (still
//! read, for servers that keep them). Both give the same lines to the readers
//! (`online::life`, `online::zones`, the quest gate), so the rules of each stay theirs.
//!
//! - **Quests** (`keep-quests`, `personal-quests`): `quests = ["Generic", "0x0010A1B2"]`,
//!   Editor IDs or hex FormIDs.
//! - **Points** (`spawn-points`, `first-join`): `points = [{ place = "0x00107583", name =
//!   "Goodsprings mailbox" }]`; `place` a placed reference by Editor ID or hex FormID,
//!   `name` the one shown (left out: the reference's). `point = "camp"` in `place`'s place is
//!   a point of the quest editor's, by its file's name (§26.278).
//! - **Kit** (`start-kit`): `items = [{ form = "Caps001", count = 25 }]`; `count` 1 when
//!   left out.
//! - **Zones** (`safe-zones`): `zones = [{ cell = "GSProspectorSaloonInterior", name =
//!   "Prospector Saloon" }, { place = "0x00107583", radius = 3000, name = "Goodsprings" }]`;
//!   a whole cell, or a placed reference (or an editor's `point`) with or without a radius
//!   (`online::zones`).
//!
//! A key or a field not named here is an error naming it, so a typo is not silently
//! ignored. A form may be given as a number too (written back as hex).

use std::path::Path;

/// Which list a file holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Quests,
    Points,
    Kit,
    Zones,
}

impl List {
    /// The file's one key.
    fn key(self) -> &'static str {
        match self {
            List::Quests => "quests",
            List::Points => "points",
            List::Kit => "items",
            List::Zones => "zones",
        }
    }

    /// The fields an entry takes.
    fn fields(self) -> &'static [&'static str] {
        match self {
            List::Quests => &[],
            List::Points => &["place", "point", "name"],
            List::Kit => &["form", "count"],
            List::Zones => &["cell", "place", "point", "radius", "name"],
        }
    }
}

/// The lines of the older text files: blank lines and `#` comments left out.
pub fn text_lines(text: &str) -> Vec<String> {
    text.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty()).map(str::to_string).collect()
}

/// Read `path` as `list` (module notes): its entries as the text files' lines. An error
/// names the file.
pub fn read(path: &Path, list: List) -> Result<Vec<String>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml")) {
        parse(&text, list).map_err(|e| format!("{}: {e}", path.display()))
    } else {
        Ok(text_lines(&text))
    }
}

/// A form or a reference: a string as written, a number as hex.
fn form(v: &toml::Value, what: &str) -> Result<String, String> {
    match v {
        toml::Value::String(s) if !s.trim().is_empty() && !s.trim().contains(char::is_whitespace) => Ok(s.trim().to_string()),
        toml::Value::Integer(i) if (0..=i64::from(u32::MAX)).contains(i) => Ok(format!("0x{i:08X}")),
        _ => Err(format!("{what} is an Editor ID or a FormID (one word, or a number)")),
    }
}

/// Where an entry stands: a placed reference, or a point of the quest editor's
/// (`point:<id>`).
fn place(t: &toml::Table, what: &str) -> Result<String, String> {
    match (t.get("place"), t.get("point")) {
        (Some(p), None) => form(p, &format!("{what}.place")),
        (None, Some(toml::Value::String(p))) if nvf_quests::model::good_id(p) => Ok(format!("point:{p}")),
        (None, Some(_)) => Err(format!("{what}.point is the name of a point's file")),
        (None, None) => Err(format!("{what} has no place")),
        _ => Err(format!("{what} has a place or a point (one of them)")),
    }
}

/// A whole number above 0.
fn count(v: &toml::Value, what: &str) -> Result<i64, String> {
    match v {
        toml::Value::Integer(i) if *i > 0 => Ok(*i),
        _ => Err(format!("{what} is a whole number above 0")),
    }
}

/// A TOML list file's entries as the text files' lines (module notes).
pub fn parse(text: &str, list: List) -> Result<Vec<String>, String> {
    let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string().trim().to_string())?;
    let key = list.key();
    if let Some(other) = table.keys().find(|k| k.as_str() != key) {
        return Err(format!("{other}: not a key of this file (it holds {key} = [...])"));
    }
    let Some(entries) = table.get(key) else { return Ok(Vec::new()) };
    let toml::Value::Array(entries) = entries else { return Err(format!("{key} is a list: {key} = [...]")) };
    let mut out = Vec::new();
    for (n, entry) in entries.iter().enumerate() {
        let what = format!("{key}[{}]", n + 1);
        if list == List::Quests {
            out.push(form(entry, &what)?);
            continue;
        }
        let toml::Value::Table(t) = entry else { return Err(format!("{what} is a table: {{ {} = ... }}", list.fields()[0])) };
        if let Some(other) = t.keys().find(|k| !list.fields().contains(&k.as_str())) {
            return Err(format!("{what}: {other} is not a field of it ({})", list.fields().join(", ")));
        }
        let field = |f: &str| t.get(f);
        let name = match field("name") {
            Some(toml::Value::String(s)) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
            Some(_) => return Err(format!("{what}.name is text")),
            None => None,
        };
        let need = |f: &str| field(f).ok_or_else(|| format!("{what} has no {f}"));
        let line = match list {
            List::Quests => unreachable!(),
            List::Points => {
                let place = place(t, &what)?;
                name.map_or(place.clone(), |n| format!("{place} {n}"))
            }
            List::Kit => {
                let form = form(need("form")?, &format!("{what}.form"))?;
                let n = field("count").map(|c| count(c, &format!("{what}.count"))).transpose()?.unwrap_or(1);
                format!("{form} {n}")
            }
            List::Zones => {
                let mut words = match (field("cell"), field("place").or(field("point"))) {
                    (Some(c), None) => {
                        if field("radius").is_some() {
                            return Err(format!("{what}: a cell takes no radius"));
                        }
                        vec![format!("cell:{}", form(c, &format!("{what}.cell"))?)]
                    }
                    (None, Some(_)) => {
                        let mut w = vec![place(t, &what)?];
                        if let Some(r) = field("radius") {
                            w.push(count(r, &format!("{what}.radius"))?.to_string());
                        } else if name.as_ref().and_then(|n| n.split_whitespace().next()).is_some_and(|w| w.parse::<f32>().is_ok()) {
                            return Err(format!("{what}: a name starting with a number needs a radius before it"));
                        }
                        w
                    }
                    _ => return Err(format!("{what} has a cell, a place or a point (one of them)")),
                };
                words.extend(name);
                words.join(" ")
            }
        };
        out.push(line);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quests_read_as_names() {
        let got = parse("quests = [\n  # a group\n  \"Generic\",\n  \"0x0010A1B2\",\n  1234,\n]\n", List::Quests).unwrap();
        assert_eq!(got, ["Generic", "0x0010A1B2", "0x000004D2"]);
    }

    #[test]
    fn points_kit_and_zones_read_as_the_text_files_lines() {
        let points = parse("points = [{ place = \"0x00107583\", name = \"Goodsprings mailbox\" }, { place = \"GSSchool\" }]", List::Points).unwrap();
        assert_eq!(points, ["0x00107583 Goodsprings mailbox", "GSSchool"]);
        let kit = parse("items = [{ form = \"Caps001\", count = 25 }, { form = \"Stimpak\" }]", List::Kit).unwrap();
        assert_eq!(kit, ["Caps001 25", "Stimpak 1"]);
        let zones = parse("zones = [{ cell = \"GSProspectorSaloonInterior\", name = \"Prospector Saloon\" }, { place = \"0x00107583\", radius = 3000, name = \"Goodsprings\" }, { place = \"NVFZone\" }]", List::Zones).unwrap();
        assert_eq!(zones, ["cell:GSProspectorSaloonInterior Prospector Saloon", "0x00107583 3000 Goodsprings", "NVFZone"]);
        // The quest editor's points.
        assert_eq!(parse("points = [{ point = \"camp\", name = \"The camp\" }]", List::Points).unwrap(), ["point:camp The camp"]);
        assert_eq!(parse("zones = [{ point = \"camp\", radius = 900 }]", List::Zones).unwrap(), ["point:camp 900"]);
        assert!(parse("points = [{ point = \"camp\", place = \"A\" }]", List::Points).is_err());
    }

    #[test]
    fn an_empty_file_or_list_is_no_entry() {
        assert!(parse("# nothing yet\n", List::Points).unwrap().is_empty());
        assert!(parse("zones = []", List::Zones).unwrap().is_empty());
    }

    #[test]
    fn a_wrong_key_or_field_is_an_error_naming_it() {
        assert!(parse("point = []", List::Points).unwrap_err().contains("point"));
        assert!(parse("items = [{ from = \"Caps001\" }]", List::Kit).unwrap_err().contains("from"));
        assert!(parse("items = [{ form = \"Caps001\", count = 0 }]", List::Kit).unwrap_err().contains("count"));
        assert!(parse("zones = [{ cell = \"A\", place = \"B\" }]", List::Zones).is_err());
        assert!(parse("zones = [{ cell = \"A\", radius = 10 }]", List::Zones).is_err());
        assert!(parse("points = [{ place = \"two words\" }]", List::Points).is_err());
    }

    #[test]
    fn the_templates_read() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/online/server");
        for (file, list, least) in [
            ("quests/keep-quests.toml", List::Quests, 100),
            ("quests/personal-quests.toml", List::Quests, 0),
            ("players/spawn-points.toml", List::Points, 1),
            ("players/first-join.toml", List::Points, 1),
            ("players/start-kit.toml", List::Kit, 1),
            ("world/safe-zones.toml", List::Zones, 0),
        ] {
            let got = read(&dir.join(file), list).unwrap_or_else(|e| panic!("{e}"));
            assert!(got.len() >= least, "{file}: {} entries", got.len());
        }
    }

    #[test]
    fn text_files_still_read() {
        assert_eq!(text_lines("# c\n0x1 A b\n\nCaps001 25 # caps\n"), ["0x1 A b", "Caps001 25"]);
    }
}
