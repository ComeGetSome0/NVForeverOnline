//! The server's files of rules read again while it runs (docs/design/online-server.md
//! §26.278): loot presets, merchants, events, safe zones, respawn points and the points factions
//! capture (§26.294). Main reads each once as the server starts, as before; after that:
//!
//! - **From the quest editor**: what an author publishes is read here first by the same code
//!   ([`wrong`]), and refused with its words, before a file is touched. Once kept, the files
//!   that changed are read again ([`reload`]).
//! - **By hand**: `rules reload` in the server's window after a file was changed.
//! - Each part looks at its list's turn ([`Live::turn`]) and takes the new rules at its next
//!   round: goods given and an event under way stay as they are (the part's own notes).
//! - A zone, a respawn point or a part of a capture point may stand on one of the quest
//!   editor's points (`{ point = "camp" }`, `point:camp`): [`spot`] is where that is.
//!
//! Log: `rules: ...`.

use bevy::log::{info, warn};
use fnv_sim::FormId;
use nvf_quests::rows::Sort;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{OnceLock, RwLock};

/// A file's rules, which may be read again. Those of before stay in memory for whoever still
/// looks at them (an event under way): a few kilobytes a change.
pub struct Live<T: 'static> {
    now: RwLock<&'static [T]>,
    turn: AtomicU32,
}

impl<T> Live<T> {
    pub const fn new() -> Live<T> {
        Live { now: RwLock::new(&[]), turn: AtomicU32::new(0) }
    }

    pub fn put(&self, rules: Vec<T>) {
        *self.now.write().unwrap_or_else(|e| e.into_inner()) = Vec::leak(rules);
        self.turn.fetch_add(1, Ordering::Release);
    }

    pub fn get(&self) -> &'static [T] {
        *self.now.read().unwrap_or_else(|e| e.into_inner())
    }

    /// How many times they were read: another number is other rules.
    pub fn turn(&self) -> u32 {
        self.turn.load(Ordering::Acquire)
    }
}

static FILES: OnceLock<BTreeMap<Sort, PathBuf>> = OnceLock::new();

/// The files the server's settings name (main, at start), in the order of [`Sort`]: loot,
/// merchants, events, safe zones, respawn points, capture points.
pub fn set_files(files: [Option<&Path>; nvf_quests::rows::KINDS]) {
    let _ = FILES.set(nvf_quests::rows::SORTS.into_iter().zip(files).filter_map(|(s, f)| Some((s, f?.to_path_buf()))).collect());
}

/// The files whose rules the quest editor may change: TOML ones.
pub fn files() -> BTreeMap<Sort, PathBuf> {
    let of = |f: &Path| f.to_str().is_some_and(nvf_quests::folder::rules_file);
    FILES.get().map(|f| f.iter().filter(|(_, p)| of(p)).map(|(s, p)| (*s, p.clone())).collect()).unwrap_or_default()
}

/// What of `texts` (a file's new text each) this server would not take, in its own words.
pub fn wrong(texts: &BTreeMap<Sort, String>) -> Vec<String> {
    use crate::server_lists::{parse, List};
    let mut out = Vec::new();
    let mut say = |sort: Sort, r: Result<(), String>| out.extend(r.err().map(|e| format!("{}: {e}", sort.key())));
    let loot = match texts.get(&Sort::Loot).map(|t| super::loot::parse(t)) {
        Some(Ok(l)) => Some(l),
        Some(Err(e)) => {
            say(Sort::Loot, Err(e));
            None
        }
        None => None,
    };
    let presets = loot.as_deref().unwrap_or_else(|| super::loot::presets());
    // The merchants there are must still find their goods among the new presets.
    let vendors = match (texts.get(&Sort::Vendor), &loot, files().get(&Sort::Vendor)) {
        (Some(t), ..) => Some(t.clone()),
        (None, Some(_), Some(f)) => std::fs::read_to_string(f).ok(),
        _ => None,
    };
    if let Some(t) = vendors {
        say(Sort::Vendor, super::vendors::parse(&t, presets).map(drop));
    }
    if let Some(t) = texts.get(&Sort::Event) {
        say(Sort::Event, super::events::parse(t).map(drop));
    }
    if let Some(t) = texts.get(&Sort::Zone) {
        say(Sort::Zone, parse(t, List::Zones).map(drop));
    }
    if let Some(t) = texts.get(&Sort::Respawn) {
        say(Sort::Respawn, parse(t, List::Points).map(drop));
    }
    if let Some(t) = texts.get(&Sort::Capture) {
        say(Sort::Capture, super::captures::parse(t).map(drop));
    }
    out
}

/// Read the files of `sorts` again (module notes). A file that has gone wrong leaves its
/// rules as they were, with its words in the answer.
pub fn reload(sorts: &BTreeSet<Sort>) -> Result<String, String> {
    let Some(files) = FILES.get() else { return Err("the server is not started yet".into()) };
    let (mut done, mut bad) = (Vec::new(), Vec::new());
    for sort in sorts {
        let Some(file) = files.get(sort).map(PathBuf::as_path) else { continue };
        let read = match sort {
            Sort::Loot => super::loot::set_file(Some(file)).map(|n| format!("{n} loot presets")),
            Sort::Vendor => super::vendors::set_file(Some(file)).map(|n| format!("{n} vendor rules")),
            Sort::Event => super::events::set_file(Some(file)).map(|n| format!("{n} events")),
            Sort::Zone => crate::online::zones::set_file(Some(file)).map(|()| format!("{} safe zones", crate::online::zones::LINES.get().len())),
            Sort::Respawn => crate::online::life::set_spawn_points(Some(file)).map(|n| format!("{n} respawn points")),
            Sort::Capture => super::captures::set_file(Some(file)).map(|n| format!("{n} capture points")),
        };
        match read {
            Ok(n) => done.push(n),
            Err(e) => bad.push(format!("{} stay as they were: {e}", sort.key())),
        }
    }
    for b in &bad {
        warn!("rules: {b}");
    }
    if !done.is_empty() {
        info!("rules: read again: {}", done.join(", "));
    }
    if !bad.is_empty() {
        return Err(bad.join("; "));
    }
    Ok(if done.is_empty() { "server.toml names no file of rules (loot, vendors, events, safe-zones, spawn-points, captures)".into() } else { format!("read again: {}", done.join(", ")) })
}

/// Where the quest editor's point `id` is: its cell, the feet and the heading (radians).
pub(super) fn spot(game: &fnv_game::Game<'_>, id: &str) -> Result<(FormId, [f32; 3], f32), String> {
    let p = super::quests::point_of(id).ok_or_else(|| format!("no point {id:?} of the quest editor"))?;
    let pos = [p.x, p.y, p.z];
    let at = fnv_game::functions::console::form(game, &p.cell).map_err(|e| format!("point {id}: {e}"))?;
    if game.data.sig(at) != Some(*b"WRLD") {
        return Ok((at, pos, p.yaw.to_radians()));
    }
    let sq = fnv_world::cell_of(pos[0], pos[1]);
    let cell = game.world.placed.world_grid.get(&at).and_then(|g| g.get(&sq)).copied().ok_or_else(|| format!("point {id}: {} has no cell there", p.cell))?;
    Ok((cell, pos, p.yaw.to_radians()))
}

/// How far what a row puts at the point `what` names leans there (radians, about x and y).
pub(super) fn lean(what: &str) -> [f32; 2] {
    let p = what.split_whitespace().next().and_then(point_named).and_then(super::quests::point_of);
    p.map_or([0.0; 2], |p| [p.lean_x.to_radians(), p.lean_y.to_radians()])
}

/// The id after `point:` of a line of a list (`server_lists`).
pub(super) fn point_named(form: &str) -> Option<&str> {
    form.strip_prefix(nvf_quests::rows::POINT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_are_read_before_they_are_kept() {
        let of = |s: Sort, t: &str| BTreeMap::from([(s, t.to_string())]);
        assert!(wrong(&of(Sort::Loot, "[a]\nitems = ['Caps001 5']\n")).is_empty());
        assert!(wrong(&of(Sort::Loot, "[a]\n"))[0].starts_with("loot: "));
        // Goods go by the presets that come with them.
        let mut both = of(Sort::Vendor, "[chet]\nmerchant = 'GSChet'\ngoods = ['a']\n");
        assert_eq!(wrong(&both).len(), 1);
        both.insert(Sort::Loot, "[a]\nitems = ['Caps001 5']\n".into());
        assert!(wrong(&both).is_empty());
        assert_eq!(wrong(&of(Sort::Event, "[e]\nevery = 5\nopen = 10\n")).len(), 1);
        assert!(wrong(&of(Sort::Zone, "zones = [{ point = \"camp\", radius = 800, name = \"Camp\" }]")).is_empty());
        assert_eq!(wrong(&of(Sort::Respawn, "points = [{ name = \"Camp\" }]")).len(), 1);
        let dam = "[dam]\nterminal = 'point:gate'\nchest = 'point:box'\nzone = 'point:gate 900'\nloot = 'a'\n";
        assert!(wrong(&of(Sort::Capture, dam)).is_empty());
        assert_eq!(wrong(&of(Sort::Capture, &format!("{dam}players = 0\n"))).len(), 1);
    }

    #[test]
    fn another_turn_is_other_rules() {
        static L: Live<u8> = Live::new();
        let (first, turn) = (L.get(), L.turn());
        assert!(first.is_empty());
        L.put(vec![1, 2]);
        assert_eq!((L.get(), L.turn()), ([1, 2].as_slice(), turn + 1));
    }
}
