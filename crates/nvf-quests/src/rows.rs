//! The server's rules an author may change with the quests (docs/design/online-server.md
//! §26.278): loot presets, merchants, events, safe zones, respawn points and the points
//! factions capture (§26.294). Each kind is a
//! file of the server's own, named by a key of its server.toml ([`Sort::key`]), and that file
//! stays the one place they are kept in: the server reads nothing else, and its owner may go
//! on writing it by hand.
//!
//! - A **row** ([`Row`]) is one `[name]` table of the file (all but the two lists), or one
//!   entry of its list (`zones`, `points`): its keys with their values as text, in the file's
//!   order. What a value may be is the server's own reading's to say.
//! - **Written** ([`write`]): only the values that changed. Comments, the order, and everything
//!   else in the file stay as its owner wrote them.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, Value};

/// The most rows of one kind a server takes from its authors.
pub const MOST: usize = 2000;
/// The longest name and value, in letters.
pub const MOST_TEXT: usize = 300;
/// The most values of one key.
pub const MOST_LIST: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sort {
    Loot,
    Vendor,
    Event,
    Zone,
    Respawn,
    Capture,
}

/// How many kinds there are.
pub const KINDS: usize = 6;
pub const SORTS: [Sort; KINDS] = [Sort::Loot, Sort::Vendor, Sort::Event, Sort::Zone, Sort::Respawn, Sort::Capture];

/// What stands before a point's id where a value may be a reference of the game too, or a
/// point of the editor: `point:<id>` (the server's rules.rs, `point_named`).
pub const POINT: &str = "point:";
/// The keys of a capture whose values are such places.
pub const PLACES: [&str; 4] = ["terminal", "chest", "zone", "map"];

impl Sort {
    /// The key of server.toml with its file.
    pub fn key(self) -> &'static str {
        match self {
            Sort::Loot => "loot",
            Sort::Vendor => "vendors",
            Sort::Event => "events",
            Sort::Zone => "safe-zones",
            Sort::Respawn => "spawn-points",
            Sort::Capture => "captures",
        }
    }

    /// Its name in a message.
    pub fn word(self) -> &'static str {
        match self {
            Sort::Loot => "loot",
            Sort::Vendor => "vendor",
            Sort::Event => "event",
            Sort::Zone => "zone",
            Sort::Respawn => "respawn",
            Sort::Capture => "capture",
        }
    }

    pub fn of_word(w: &str) -> Option<Sort> {
        SORTS.into_iter().find(|s| s.word() == w)
    }

    /// The template's place in the server's folder, for one who has no such file yet.
    pub fn template(self) -> &'static str {
        match self {
            Sort::Loot => "economy/loot.toml",
            Sort::Vendor => "economy/vendors.toml",
            Sort::Event => "world/events.toml",
            Sort::Zone => "world/safe-zones.toml",
            Sort::Respawn => "players/spawn-points.toml",
            Sort::Capture => "world/captures.toml",
        }
    }

    /// The list the file holds; `None`: a table a row.
    fn list(self) -> Option<&'static str> {
        match self {
            Sort::Zone => Some("zones"),
            Sort::Respawn => Some("points"),
            _ => None,
        }
    }

    /// The keys a row may have.
    pub fn keys(self) -> &'static [&'static str] {
        match self {
            Sort::Loot => &["containers", "picks", "items"],
            Sort::Vendor => &["merchant", "merchants", "goods", "keep", "caps", "restock", "buy", "sell", "present"],
            Sort::Event => &[
                "door", "cell", "needs", "times", "every", "first", "open", "warn", "close-warn", "on-close", "reset", "name", "say-warn", "say-open", "say-close-warn", "say-close", "say-moved", "loot",
            ],
            Sort::Zone => &["cell", "place", "point", "radius", "name"],
            Sort::Respawn => &["place", "point", "name"],
            Sort::Capture => &["title", "terminal", "table", "zone", "chest", "loot", "hold-minutes", "open-seconds", "players", "minutes", "map", "loot-minutes", "stack"],
        }
    }

    /// The keys with several values.
    fn many(self, key: &str) -> bool {
        match self {
            Sort::Loot => matches!(key, "containers" | "items"),
            Sort::Vendor => matches!(key, "merchant" | "merchants" | "goods"),
            Sort::Event => matches!(key, "needs" | "warn" | "close-warn" | "loot"),
            _ => false,
        }
    }

    /// The keys whose values are written as numbers when they are.
    fn number(self, key: &str) -> bool {
        matches!(key, "picks" | "caps" | "restock" | "buy" | "sell" | "times" | "every" | "first" | "open" | "warn" | "close-warn" | "radius" | "hold-minutes" | "open-seconds" | "loot-minutes" | "stack" | "players" | "minutes")
    }

    /// A name of one word: the file's own rule, and commands take it.
    pub fn one_word(self) -> bool {
        self.list().is_none()
    }
}

/// What a row is known by.
pub type Id = (Sort, String);

/// A row: each key with its values.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Row {
    pub keys: Vec<Vec<String>>,
}

/// A row in a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Named {
    pub sort: Sort,
    pub name: String,
    pub keys: Vec<Vec<String>>,
}

impl Named {
    pub fn of((sort, name): &Id, row: &Row) -> Named {
        Named { sort: *sort, name: name.clone(), keys: row.keys.clone() }
    }

    pub fn id(&self) -> Id {
        (self.sort, self.name.clone())
    }

    pub fn row(&self) -> Row {
        Row { keys: self.keys.clone() }
    }
}

impl Row {
    pub fn with(pairs: &[(&str, &[&str])]) -> Row {
        Row { keys: pairs.iter().map(|(k, v)| std::iter::once(*k).chain(v.iter().copied()).map(String::from).collect()).collect() }
    }

    /// The values of `key`; none: it is not in the row.
    pub fn list(&self, key: &str) -> &[String] {
        self.keys.iter().find(|k| k.first().is_some_and(|k| k == key)).map_or(&[], |k| &k[1..])
    }

    pub fn has(&self, key: &str) -> bool {
        self.keys.iter().any(|k| k.first().is_some_and(|k| k == key))
    }

    /// The value of `key`; "" when it is not in the row.
    pub fn text(&self, key: &str) -> &str {
        self.list(key).first().map_or("", String::as_str)
    }

    pub fn put(&mut self, key: &str, values: Vec<String>) {
        let new: Vec<String> = std::iter::once(key.to_string()).chain(values).collect();
        match self.keys.iter_mut().find(|k| k.first().is_some_and(|k| k == key)) {
            Some(k) => *k = new,
            None => self.keys.push(new),
        }
    }

    pub fn drop_key(&mut self, key: &str) {
        self.keys.retain(|k| k.first().is_none_or(|k| k != key));
    }

    /// `key` with this one value; "": the key goes, and the server's default stands.
    pub fn set(&mut self, key: &str, value: &str) {
        if value.trim().is_empty() {
            self.drop_key(key);
        } else {
            self.put(key, vec![value.trim().to_string()]);
        }
    }

    /// `key` with these values; none: the key goes.
    pub fn set_list(&mut self, key: &str, values: Vec<String>) {
        if values.is_empty() {
            self.drop_key(key);
        } else {
            self.put(key, values);
        }
    }

    /// The point of the editor that `key` names, and what follows it (a zone's radius);
    /// `None`: it names none.
    pub fn point_in(&self, key: &str) -> Option<(&str, &str)> {
        let rest = self.text(key).trim().strip_prefix(POINT)?;
        Some(rest.split_once(char::is_whitespace).map_or((rest, ""), |(id, r)| (id, r.trim())))
    }

    /// Every point of the editor it goes by: the one it stands on, or those of a capture.
    pub fn points(&self) -> impl Iterator<Item = &str> {
        let own = Some(self.text("point")).filter(|p| !p.is_empty());
        own.into_iter().chain(PLACES.into_iter().filter_map(|k| Some(self.point_in(k)?.0)))
    }

    /// The point `from` is called `to` now.
    pub fn rename_point(&mut self, from: &str, to: &str) {
        if self.text("point") == from {
            self.set("point", to);
        }
        for k in PLACES {
            if let Some((_, rest)) = self.point_in(k).filter(|(p, _)| *p == from) {
                let new = format!("{POINT}{to} {rest}");
                self.set(k, &new);
            }
        }
    }

    /// Whether it can be a row of `sort` at all: its keys, how many values, how long.
    pub fn fits(&self, sort: Sort) -> bool {
        let short = |s: &String| s.chars().count() <= MOST_TEXT && !s.chars().any(char::is_control);
        let mut seen = std::collections::BTreeSet::new();
        self.keys.iter().all(|k| {
            let Some(key) = k.first() else { return false };
            let n = k.len() - 1;
            sort.keys().contains(&key.as_str()) && seen.insert(key) && n <= MOST_LIST && (sort.many(key) || n == 1) && k.iter().all(short)
        })
    }
}

/// Whether `name` can be a row's: one word where the file asks for one.
pub fn good_name(sort: Sort, name: &str) -> bool {
    let n = name.trim();
    !n.is_empty() && n == name && n.chars().count() <= 80 && !n.chars().any(char::is_control) && !(sort.one_word() && n.contains(char::is_whitespace))
}

/// The rows of `sort` in `rows`.
pub fn of(rows: &BTreeMap<Id, Row>, sort: Sort) -> impl Iterator<Item = (&String, &Row)> {
    rows.iter().filter(move |((s, _), _)| *s == sort).map(|((_, n), r)| (n, r))
}

/// A value as the server reads it (server_config.rs, `scalar`).
fn text_of(v: &Value) -> Option<String> {
    Some(match v {
        Value::String(s) => s.value().clone(),
        Value::Integer(i) => i.value().to_string(),
        Value::Float(f) => f.value().to_string(),
        Value::Boolean(b) => if *b.value() { "on" } else { "off" }.to_string(),
        _ => return None,
    })
}

/// A key's values; `None`: it is neither a value nor a list of them.
fn values_of(v: &Value) -> Option<Vec<String>> {
    match v {
        Value::Array(a) => a.iter().map(text_of).collect(),
        v => text_of(v).map(|t| vec![t]),
    }
}

/// The keys of a table, as a row has them.
fn row_of<'a>(what: &str, keys: impl Iterator<Item = (&'a str, &'a Value)>) -> Result<Row, String> {
    let mut row = Row::default();
    for (k, v) in keys {
        let v = values_of(v).ok_or_else(|| format!("{what}: {k} is no value and no list of values"))?;
        row.keys.push(std::iter::once(k.to_ascii_lowercase()).chain(v).collect());
    }
    Ok(row)
}

/// What an entry of a list is known by: its name, else what it stands on; one that comes
/// again has a number.
fn entry_name(row: &Row, taken: &[String]) -> String {
    let base = ["name", "point", "place", "cell"].iter().map(|k| row.text(k).trim()).find(|t| !t.is_empty()).unwrap_or("?").to_string();
    if !taken.contains(&base) {
        return base;
    }
    (2..).map(|n| format!("{base} ({n})")).find(|n| !taken.contains(n)).expect("a number is free")
}

fn parse(text: &str) -> Result<DocumentMut, String> {
    text.trim_start_matches('\u{feff}').parse::<DocumentMut>().map_err(|e| e.to_string().trim().to_string())
}

/// An entry of a list file: its keys.
fn entry(what: &str, v: &Value) -> Result<Row, String> {
    let t = v.as_inline_table().ok_or_else(|| format!("{what} is a list of {{ ... }}"))?;
    row_of(what, t.iter())
}

/// The rows of a file's text, in its order.
pub fn read(sort: Sort, text: &str) -> Result<Vec<(String, Row)>, String> {
    let doc = parse(text)?;
    let mut out: Vec<(String, Row)> = Vec::new();
    let mut names = Vec::new();
    match sort.list() {
        Some(key) => {
            let rows: Vec<Row> = match doc.get(key) {
                None => Vec::new(),
                Some(Item::Value(Value::Array(a))) => a.iter().map(|v| entry(key, v)).collect::<Result<_, _>>()?,
                // `[[zones]]` is the same to the server.
                Some(Item::ArrayOfTables(a)) => a.iter().map(|t| table_row(key, t)).collect::<Result<_, _>>()?,
                Some(_) => return Err(format!("{key} is a list: {key} = [...]")),
            };
            for r in rows {
                let name = entry_name(&r, &names);
                names.push(name.clone());
                out.push((name, r));
            }
        }
        None => {
            for (name, item) in doc.iter() {
                let t = item.as_table().ok_or_else(|| format!("{name} stands before the first [name]"))?;
                out.push((name.to_string(), table_row(name, t)?));
            }
        }
    }
    Ok(out)
}

fn table_row(what: &str, t: &Table) -> Result<Row, String> {
    row_of(what, t.iter().map(|(k, v)| v.as_value().map(|v| (k, v)).ok_or_else(|| format!("{what}: {k} is a table in a table"))).collect::<Result<Vec<_>, _>>()?.into_iter())
}

/// `text` as a value: a number where the key takes one, else in the quotes the files have.
fn value(sort: Sort, key: &str, text: &str) -> Value {
    if sort.number(key) {
        if let Ok(i) = text.parse::<i64>() {
            return i.into();
        }
        if let Some(f) = text.parse::<f64>().ok().filter(|f| f.is_finite()) {
            return f.into();
        }
    }
    let plain = !text.contains(['\'', '\n', '\r']) && !text.chars().any(char::is_control);
    // Entries of a list have "..." in the templates.
    plain.then(|| format!("'{text}'").parse::<Value>().ok()).flatten().filter(|_| sort.list().is_none()).unwrap_or_else(|| text.into())
}

/// The words of `raw` on the line it begins in, and the rest.
fn first_line(raw: Option<&str>) -> (String, String) {
    let raw = raw.unwrap_or_default();
    let (a, b) = raw.split_at(raw.find('\n').unwrap_or(if raw.contains('#') { raw.len() } else { 0 }));
    (a.trim_end().to_string(), b.to_string())
}

/// The list `new` in place of `old`: a value that stays keeps its line and its comment.
fn array(sort: Sort, key: &str, old: Option<&Array>, new: &[String]) -> Array {
    // Each value with the words after it on its line, which the file has before the next one.
    let mut left: Vec<Option<(Value, String)>> = Vec::new();
    let mut end = String::new();
    if let Some(old) = old.filter(|a| !a.is_empty()) {
        for v in old.iter() {
            let (after, own) = first_line(v.decor().prefix().and_then(|p| p.as_str()));
            if let Some(Some((_, a))) = left.last_mut() {
                *a = after;
            }
            let mut v = v.clone();
            v.decor_mut().set_prefix(own);
            left.push(Some((v, String::new())));
        }
        let (after, own) = first_line(old.trailing().as_str());
        if let Some(Some((_, a))) = left.last_mut() {
            *a = after;
        }
        end = own;
    }
    // A line a value, where it was so or where there are more than fit in one.
    let broken = |v: &Option<(Value, String)>| v.as_ref().is_some_and(|(v, _)| v.decor().prefix().and_then(|p| p.as_str()).is_some_and(|p| p.contains('\n')));
    let lines = left.iter().any(broken) || matches!(key, "items" | "loot") || new.len() > 12;
    let mut out = Array::new();
    let mut after = String::new();
    for (i, t) in new.iter().enumerate() {
        let was = left.iter_mut().find(|v| v.as_ref().is_some_and(|(v, _)| text_of(v).as_ref() == Some(t))).and_then(Option::take);
        let (mut v, next) = was.unwrap_or_else(|| (value(sort, key, t), String::new()));
        let own = v.decor().prefix().and_then(|p| p.as_str()).unwrap_or_default().to_string();
        let own = match (lines, own.contains('\n')) {
            (true, true) => own,
            (true, false) => "\n  ".into(),
            (false, _) if i == 0 => String::new(),
            (false, _) => " ".into(),
        };
        v.decor_mut().set_prefix(format!("{after}{own}"));
        v.decor_mut().set_suffix("");
        out.push_formatted(v);
        after = next;
    }
    if lines && !out.is_empty() {
        out.set_trailing(format!("{after}{}", if end.contains('\n') { end.as_str() } else { "\n" }));
        out.set_trailing_comma(true);
    }
    out
}

/// The keys `row` has no more, and those that are new or other in it than in `was`.
fn changes(was: &Row, row: &Row) -> (Vec<String>, Vec<String>) {
    let key = |k: &Vec<String>| k.first().cloned().unwrap_or_default();
    let gone = was.keys.iter().map(key).filter(|k| !row.has(k)).collect();
    let new = row.keys.iter().filter(|k| !was.keys.contains(k)).map(key).collect();
    (gone, new)
}

/// The value of `key` for `row`: a list, or the one value.
fn item(sort: Sort, key: &str, old: Option<&Value>, row: &Row) -> Value {
    let list = row.list(key);
    let mut v = if sort.many(key) && !(list.len() == 1 && (key.starts_with("merchant") || old.is_some_and(|o| !o.is_array()))) {
        Value::Array(array(sort, key, old.and_then(Value::as_array), list))
    } else {
        value(sort, key, list.first().map_or("", String::as_str))
    };
    if let Some(o) = old {
        *v.decor_mut() = o.decor().clone();
    }
    v
}

fn change_table(sort: Sort, t: &mut Table, was: &Row, row: &Row) {
    let (gone, new) = changes(was, row);
    let real = |t: &Table, k: &str| t.iter().map(|(n, _)| n.to_string()).find(|n| n.eq_ignore_ascii_case(k));
    for k in gone {
        if let Some(k) = real(t, &k) {
            t.remove(&k);
        }
    }
    for k in new {
        let name = real(t, &k).unwrap_or_else(|| k.clone());
        let v = item(sort, &k, t.get(&name).and_then(Item::as_value), row);
        match t.get_mut(&name) {
            Some(i) => *i = Item::Value(v),
            None => {
                t.insert(&name, Item::Value(v));
            }
        }
    }
}

fn change_entry(sort: Sort, t: &mut InlineTable, was: &Row, row: &Row) {
    let (gone, new) = changes(was, row);
    for k in gone {
        t.remove(&k);
    }
    for k in new {
        let mut v = item(sort, &k, None, row);
        v.decor_mut().clear();
        t.insert(&k, v);
    }
    t.fmt();
}

/// `text` with the rows `want` in it, in place of what it has under those names (`None`: the
/// row goes); the rest stays byte for byte (module notes).
pub fn write(sort: Sort, text: &str, want: &BTreeMap<String, Option<Row>>) -> Result<String, String> {
    let there = read(sort, text)?;
    let mut doc = parse(text)?;
    match sort.list() {
        Some(key) => write_list(sort, key, &mut doc, &there, want)?,
        None => write_tables(sort, &mut doc, &there, want),
    }
    let mut out = doc.to_string();
    // A row that has become the file's first brings the line between it and the one before.
    if !text.starts_with('\n') {
        out = out.trim_start_matches(['\r', '\n']).to_string();
    }
    // What is written says what was asked, and nothing else changed.
    let mut right: BTreeMap<String, Row> = there.into_iter().collect();
    for (n, r) in want {
        match r {
            Some(r) => right.insert(n.clone(), r.clone()),
            None => right.remove(n),
        };
    }
    let same = |a: &Row, b: &Row| {
        let sorted = |r: &Row| {
            let mut k = r.keys.clone();
            k.sort();
            k
        };
        sorted(a) == sorted(b)
    };
    let got: BTreeMap<String, Row> = read(sort, &out)?.into_iter().collect();
    if got.len() != right.len() || !right.iter().all(|(n, r)| got.get(n).is_some_and(|g| same(g, r))) {
        return Err(format!("the {} file cannot be changed as asked: a name in it is another's", sort.key()));
    }
    Ok(out)
}

fn write_tables(sort: Sort, doc: &mut DocumentMut, there: &[(String, Row)], want: &BTreeMap<String, Option<Row>>) {
    for (name, row) in want {
        let was = there.iter().find(|(n, _)| n == name).map(|(_, r)| r);
        match (row, was) {
            (Some(row), Some(was)) => {
                if let Some(t) = doc.get_mut(name).and_then(Item::as_table_mut) {
                    change_table(sort, t, was, row);
                }
            }
            (Some(row), None) => {
                let mut t = Table::new();
                if !doc.is_empty() || !doc.trailing().as_str().unwrap_or_default().trim().is_empty() {
                    t.decor_mut().set_prefix("\n");
                }
                change_table(sort, &mut t, &Row::default(), row);
                // A file with nothing but its words: they stay above the first.
                if doc.is_empty() {
                    let words = doc.trailing().as_str().unwrap_or_default().to_string();
                    if !words.is_empty() {
                        t.decor_mut().set_prefix(format!("{}\n\n", words.trim_end()));
                        doc.set_trailing("");
                    }
                }
                doc.insert(name, Item::Table(t));
            }
            (None, Some(_)) => {
                // The words above it that are not its own (another block of them) stay.
                let words = doc.get(name).and_then(Item::as_table).and_then(|t| t.decor().prefix()).and_then(|p| p.as_str()).unwrap_or_default().to_string();
                let next = there.iter().position(|(n, _)| n == name).and_then(|i| there.get(i + 1..)).into_iter().flatten().map(|(n, _)| n).find(|n| doc.contains_key(n)).cloned();
                doc.remove(name);
                let Some(end) = words.trim_end_matches(['\n', '\r', ' ']).rfind("\n\n").map(|i| i + 1).or_else(|| words.trim_end_matches(' ').ends_with("\n\n").then_some(words.len() - 1)) else { continue };
                let kept = words[..end].to_string();
                if kept.trim().is_empty() {
                    continue;
                }
                match next.and_then(|n| doc.get_mut(&n)).and_then(Item::as_table_mut) {
                    Some(t) => {
                        let own = t.decor().prefix().and_then(|p| p.as_str()).unwrap_or_default().to_string();
                        t.decor_mut().set_prefix(format!("{kept}{own}"));
                    }
                    None => {
                        let own = doc.trailing().as_str().unwrap_or_default().to_string();
                        doc.set_trailing(format!("{kept}{own}"));
                    }
                }
            }
            (None, None) => {}
        }
    }
}

fn write_list(sort: Sort, key: &str, doc: &mut DocumentMut, there: &[(String, Row)], want: &BTreeMap<String, Option<Row>>) -> Result<(), String> {
    // `[[zones]]` becomes a list of lines, so that both are written one way.
    if let Some(Item::ArrayOfTables(a)) = doc.get(key) {
        let a: ArrayOfTables = a.clone();
        let mut out = Array::new();
        for t in a.iter() {
            let mut v = Value::InlineTable(t.clone().into_inline_table());
            v.decor_mut().set_prefix("\n  ");
            out.push_formatted(v);
        }
        doc.insert(key, Item::Value(Value::Array(out)));
    }
    if !doc.contains_key(key) {
        doc.insert(key, Item::Value(Value::Array(Array::new())));
    }
    let a = doc.get_mut(key).and_then(Item::as_value_mut).and_then(Value::as_array_mut).ok_or_else(|| format!("{key} is a list: {key} = [...]"))?;
    let mut gone = Vec::new();
    for (i, (name, was)) in there.iter().enumerate() {
        match want.get(name) {
            Some(Some(row)) => {
                if let Some(t) = a.get_mut(i).and_then(Value::as_inline_table_mut) {
                    change_entry(sort, t, was, row);
                }
            }
            Some(None) => gone.push(i),
            None => {}
        }
    }
    for i in gone.into_iter().rev() {
        a.remove(i);
    }
    for (_, row) in want.iter().filter(|(n, _)| !there.iter().any(|(t, _)| t == *n)) {
        let Some(row) = row else { continue };
        let mut t = InlineTable::new();
        change_entry(sort, &mut t, &Row::default(), row);
        let mut v = Value::InlineTable(t);
        // Under the template's examples, which are the empty list's own words.
        let words = if a.is_empty() { a.trailing().as_str().unwrap_or_default().trim_end().to_string() } else { String::new() };
        v.decor_mut().set_prefix(format!("{words}\n  "));
        if !words.is_empty() {
            a.set_trailing("\n");
        }
        a.push_formatted(v);
    }
    if !a.is_empty() {
        a.set_trailing_comma(true);
        if !a.trailing().as_str().unwrap_or_default().contains('\n') {
            a.set_trailing("\n");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn template(s: Sort) -> String {
        std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/online/server").join(s.template())).unwrap()
    }

    fn one(name: &str, row: Option<Row>) -> BTreeMap<String, Option<Row>> {
        BTreeMap::from([(name.to_string(), row)])
    }

    /// The lines only one of the two has.
    fn differ(a: &str, b: &str) -> (Vec<String>, Vec<String>) {
        let only = |x: &str, y: &str| x.lines().filter(|l| !y.lines().any(|m| m == *l)).map(str::to_string).collect();
        (only(a, b), only(b, a))
    }

    #[test]
    fn the_templates_are_read_and_nothing_changes_unasked() {
        for s in SORTS {
            let text = template(s);
            let rows = read(s, &text).unwrap_or_else(|e| panic!("{s:?}: {e}"));
            assert!(rows.iter().all(|(n, r)| good_name(s, n) && r.fits(s)), "{s:?}");
            assert_eq!(write(s, &text, &BTreeMap::new()).unwrap(), text, "{s:?}");
            let all: BTreeMap<_, _> = rows.into_iter().map(|(n, r)| (n, Some(r))).collect();
            assert_eq!(write(s, &text, &all).unwrap(), text, "{s:?}");
        }
        assert!(read(Sort::Loot, &template(Sort::Loot)).unwrap().len() > 20);
    }

    #[test]
    fn only_what_changed_is_written() {
        let text = template(Sort::Vendor);
        let mut chet = read(Sort::Vendor, &text).unwrap().into_iter().find(|(n, _)| n == "goodsprings").unwrap().1;
        chet.set("caps", "900");
        chet.set("buy", "1.2");
        chet.set_list("goods", chet.list("goods").iter().filter(|g| *g != "shop-armor-t1").cloned().chain(["shop-repair".to_string()]).collect());
        let new = write(Sort::Vendor, &text, &one("goodsprings", Some(chet))).unwrap();
        let (gone, come) = differ(&text, &new);
        assert_eq!(gone.len(), 1, "{gone:?}");
        assert_eq!(come, ["goods = ['shop-guns-t1', 'shop-ammo-t1', 'shop-cells-t1', 'shop-explosives-t1', 'shop-melee-t1', 'shop-meds-t1', 'shop-repair']", "caps = 900", "buy = 1.2"]);
        // A line of a long list, in its place.
        let text = "# all\n\n# mine\n[a]\nitems = [\n  'Caps001 5', # few\n  'Stimpak',\n]\n\n# hers\n[b]\nitems = ['X']\n";
        let row = Row::with(&[("items", &["Caps001 5", "RadAway 1-2 50%", "Stimpak"])]);
        assert_eq!(write(Sort::Loot, text, &one("a", Some(row))).unwrap(), "# all\n\n# mine\n[a]\nitems = [\n  'Caps001 5', # few\n  'RadAway 1-2 50%',\n  'Stimpak',\n]\n\n# hers\n[b]\nitems = ['X']\n");
        // Taken out with its own words; the file's stay.
        assert_eq!(write(Sort::Loot, text, &one("a", None)).unwrap(), "# all\n\n# hers\n[b]\nitems = ['X']\n");
        let new = write(Sort::Loot, text, &one("c", Some(Row::with(&[("picks", &["2-4"]), ("items", &["Y 2"])])))).unwrap();
        assert_eq!(new, format!("{text}\n[c]\npicks = '2-4'\nitems = [\n  'Y 2',\n]\n"));
    }

    #[test]
    fn zones_and_points_are_lines_of_a_list() {
        let text = template(Sort::Zone);
        let zone = Row::with(&[("point", &["camp"]), ("radius", &["800"]), ("name", &["Camp \"North\""])]);
        let new = write(Sort::Zone, &text, &one("Camp \"North\"", Some(zone.clone()))).unwrap();
        let (gone, come) = differ(&text, &new);
        assert!(gone.is_empty() && come.len() == 1, "{gone:?} {come:?}\n{new}");
        assert_eq!(read(Sort::Zone, &new).unwrap(), [("Camp \"North\"".to_string(), zone)]);
        let back = write(Sort::Zone, &new, &one("Camp \"North\"", None)).unwrap();
        assert!(read(Sort::Zone, &back).unwrap().is_empty());
        let text = template(Sort::Respawn);
        let mut row = read(Sort::Respawn, &text).unwrap()[0].1.clone();
        row.set("place", "GSMailbox");
        let new = write(Sort::Respawn, &text, &one("Goodsprings mailbox", Some(row))).unwrap();
        assert_eq!(differ(&text, &new).1, ["  { place = \"GSMailbox\", name = \"Goodsprings mailbox\" },"]);
        // An empty file is one too; two of a name have a number.
        assert_eq!(write(Sort::Respawn, "", &one("A", Some(Row::with(&[("place", &["X"]), ("name", &["A"])])))).unwrap(), "points = [\n  { place = \"X\", name = \"A\" },\n]\n");
        let two = read(Sort::Zone, "zones = [{ cell = \"A\" }, { place = \"B\", name = \"A\" }]").unwrap();
        assert_eq!(two[1].0, "A (2)");
        assert!(read(Sort::Zone, "[[zones]]\ncell = \"A\"\n").unwrap()[0].1.has("cell"));
    }

    #[test]
    fn a_row_that_is_none_is_known() {
        let loot = Row::with(&[("items", &["A", "B"])]);
        assert!(loot.fits(Sort::Loot) && !loot.fits(Sort::Vendor));
        assert!(!Row::with(&[("picks", &["1", "2"])]).fits(Sort::Loot) && !Row::with(&[("items", &["a\nb"])]).fits(Sort::Loot));
        let mut c = Row::with(&[("terminal", &["point:gate"]), ("zone", &["point:gate 900"]), ("chest", &["HooverTrunkREF"])]);
        assert!(c.fits(Sort::Capture));
        assert_eq!((c.points().collect::<Vec<_>>(), c.point_in("zone")), (vec!["gate", "gate"], Some(("gate", "900"))));
        c.rename_point("gate", "yard");
        assert_eq!((c.text("terminal"), c.text("zone"), c.text("chest")), ("point:yard", "point:yard 900", "HooverTrunkREF"));
        assert!(good_name(Sort::Zone, "Camp North") && !good_name(Sort::Loot, "Camp North") && !good_name(Sort::Zone, " ") && !good_name(Sort::Zone, "a "));
    }
}
