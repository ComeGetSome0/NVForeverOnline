//! Loot presets (private fork, docs/design/online-server.md §26.33): named sets of items
//! with counts and chances that the server rolls into containers, an event dungeon's at
//! each opening (`events`; owner, 2026-12-06: random loot in the crates, as presets).
//!
//! The file (server.toml's `loot`, `--loot <file>`; the template `tools/online/server/economy/loot.toml`),
//! TOML: one `[name]` table a preset, its `items` a list of `'<form> [count or a-b] [chance%]'`
//! (an Editor ID or a FormID; a leveled list is rolled by the game's AddItem as a script's
//! is), and optionally `picks = a-b`:
//!
//! - without `picks`, each line rolls its own chance (100% when none is written);
//! - with `picks`, that many lines (a number from a to b) are drawn, no line twice, the
//!   chances as weights.
//!
//! - `containers` (§26.161): Editor ID beginnings; every placed container whose Editor ID,
//!   or its base's, starts with one is filled by this preset on its own, not by an event
//!   (`world_loot`).
//!
//! A container a preset fills loses what it held first (`RemoveAllItems`), so the preset
//! is its loot. Rolled with the server's own random source (not saved).

use super::rules::Live;

/// A count or a range of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span(pub u32, pub u32);

impl Span {
    pub fn parse(s: &str) -> Option<Span> {
        let (a, b) = s.split_once('-').unwrap_or((s, s));
        let (a, b) = (a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?);
        (a <= b && b <= 10_000).then_some(Span(a, b))
    }

    pub fn roll(self, rng: &mut Rng) -> u32 {
        self.0 + rng.below(self.1 - self.0 + 1)
    }
}

/// One line of a preset.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub form: String,
    pub count: Span,
    /// Percent, 0 to 100.
    pub chance: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub name: String,
    pub picks: Option<Span>,
    pub entries: Vec<Entry>,
    /// The placed containers this preset fills by itself (`containers`, §26.161): Editor
    /// ID beginnings, of a placed container or of its base, any case.
    pub containers: Vec<String>,
}

/// The loot file read (TOML: a table a preset, `picks` and `items`, an item a string); an
/// error names its preset.
pub fn parse(text: &str) -> Result<Vec<Preset>, String> {
    use crate::server_config::Val;
    let mut out: Vec<Preset> = Vec::new();
    for s in crate::server_config::read_toml(text)? {
        let name = s.name.trim();
        if name.is_empty() {
            return Err("an item before the first [preset]".into());
        }
        if name.contains(char::is_whitespace) || out.iter().any(|p| p.name.eq_ignore_ascii_case(name)) {
            return Err(format!("a preset needs a name of its own, one word: [{name}]"));
        }
        let mut p = Preset { name: name.to_string(), picks: None, entries: Vec::new(), containers: Vec::new() };
        for (key, val) in &s.keys {
            let at = |e: String| format!("[{name}] {key}: {e}");
            match key.as_str() {
                "picks" => {
                    let v = val.one(key).map_err(at)?.trim();
                    p.picks = Some(Span::parse(v).filter(|s| s.1 > 0).ok_or_else(|| at(format!("picks is a number or a-b, not {v:?}")))?);
                }
                "items" => {
                    let lines = match val {
                        Val::One(v) => vec![v.clone()],
                        Val::Many(v) => v.clone(),
                    };
                    for line in lines {
                        let words: Vec<&str> = line.split_whitespace().collect();
                        let Some(form) = words.first() else { return Err(at("an empty item".into())) };
                        let mut e = Entry { form: form.to_string(), count: Span(1, 1), chance: 100.0 };
                        for w in &words[1..] {
                            if let Some(c) = w.strip_suffix('%') {
                                e.chance = c.parse::<f32>().ok().filter(|c| (0.0..=100.0).contains(c)).ok_or_else(|| at(format!("not a chance: {w:?}")))?;
                            } else {
                                e.count = Span::parse(w).filter(|s| s.1 > 0).ok_or_else(|| at(format!("not a count: {w:?}")))?;
                            }
                        }
                        p.entries.push(e);
                    }
                }
                "containers" => {
                    let names = match val {
                        Val::One(v) => vec![v.clone()],
                        Val::Many(v) => v.clone(),
                    };
                    for n in names {
                        let n = n.trim();
                        if n.is_empty() || n.contains(char::is_whitespace) {
                            return Err(at(format!("a container is an Editor ID's beginning, one word, not {n:?}")));
                        }
                        p.containers.push(n.to_string());
                    }
                }
                _ => return Err(at("unknown key (picks, items and containers are)".into())),
            }
        }
        out.push(p);
    }
    if let Some(p) = out.iter().find(|p| p.entries.is_empty()) {
        return Err(format!("preset [{}] has no items", p.name));
    }
    Ok(out)
}

pub(super) static PRESETS: Live<Preset> = Live::new();

/// Read the loot file (main, at start, and `rules`). No file: no presets.
pub fn set_file(path: Option<&std::path::Path>) -> Result<usize, String> {
    let presets = match path {
        Some(p) => {
            // A file of the builds before online stage 9 is converted first (§26.58).
            let p = &crate::config_migration::data_file(p, crate::config_migration::Kind::Loot)?;
            parse(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?).map_err(|e| format!("{}: {e}", p.display()))?
        }
        None => Vec::new(),
    };
    let n = presets.len();
    PRESETS.put(presets);
    Ok(n)
}

/// Every preset of the loot file.
pub fn presets() -> &'static [Preset] {
    PRESETS.get()
}

/// The preset `name`.
pub fn preset(name: &str) -> Option<&'static Preset> {
    find(PRESETS.get(), name)
}

/// The preset `name` of `presets`.
pub fn find<'a>(presets: &'a [Preset], name: &str) -> Option<&'a Preset> {
    presets.iter().find(|p| p.name.eq_ignore_ascii_case(name))
}

/// A small random source (xorshift64*), seeded from the clock.
pub struct Rng(u64);

impl Rng {
    pub fn new() -> Rng {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0x9E37_79B9, |d| d.as_nanos() as u64);
        Rng(t | 1)
    }

    #[cfg(test)]
    fn seeded(s: u64) -> Rng {
        Rng(s | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// 0 to n-1.
    fn below(&mut self, n: u32) -> u32 {
        (self.next() % u64::from(n.max(1))) as u32
    }

    /// 0.0 to 100.0.
    pub(in crate::online) fn percent(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32 * 100.0
    }
}

impl Default for Rng {
    fn default() -> Self {
        Rng::new()
    }
}

/// One roll of `p` (module notes): the lines that came out, each with its count.
pub fn roll<'a>(p: &'a Preset, rng: &mut Rng) -> Vec<(&'a str, u32)> {
    let mut out = Vec::new();
    match p.picks {
        None => {
            for e in &p.entries {
                if rng.percent() < e.chance {
                    out.push((e.form.as_str(), e.count.roll(rng)));
                }
            }
        }
        Some(span) => {
            let mut left: Vec<&Entry> = p.entries.iter().filter(|e| e.chance > 0.0).collect();
            for _ in 0..span.roll(rng) {
                let total: f32 = left.iter().map(|e| e.chance).sum();
                if left.is_empty() || total <= 0.0 {
                    break;
                }
                let mut at = rng.percent() / 100.0 * total;
                let i = left.iter().position(|e| {
                    at -= e.chance;
                    at < 0.0
                });
                let e = left.remove(i.unwrap_or(left.len() - 1));
                out.push((e.form.as_str(), e.count.roll(rng)));
            }
        }
    }
    out.retain(|(_, n)| *n > 0);
    out
}

/// The condition a weapon or armour put in by loot comes at: AddItem's (fnv_game's
/// `functions::items::ADDED_CONDITION`, 99.9%).
pub const ADDED_CONDITION: f32 = 0.999;

/// A roll of `preset` put in container `into` through the world itself (a weapon or armour
/// at AddItem's condition, a leveled list rolled as AddItem rolls it): what went in, in
/// words. `who` names the caller in the log.
pub fn give(game: &mut fnv_game::Game<'_>, into: fnv_sim::FormId, preset: &Preset, rng: &mut Rng, who: &str) -> Vec<String> {
    let mut got = Vec::new();
    for (form, n) in roll(preset, rng) {
        let id = match fnv_game::functions::console::form(game, form) {
            Ok(id) => id,
            Err(e) => {
                bevy::log::warn!("{who}: loot preset {}: {form:?} is no form of this load order ({e})", preset.name);
                continue;
            }
        };
        let added = match game.data.sig(id) {
            Some(s) if &s == b"WEAP" || &s == b"ARMO" => game.world.add_item_at_condition(into, id, n as i32, Some(ADDED_CONDITION)),
            _ => game.world.add_item(into, id, n as i32),
        };
        match added {
            Ok(a) => got.push(format!("{n} x {form} ({} stacks)", a.len())),
            Err(e) => bevy::log::warn!("{who}: loot: {form} into {into}: {e}"),
        }
    }
    got
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_loot_file_reads_presets_counts_and_chances() {
        let p = parse("[ammo]\npicks = '2-3'\nitems = ['AmmoMicroFusionCell 20-40 60%', # cells\n  'Stimpak 2']\n[rare]\nitems = ['WeapNVPlasmaRifle 1 15%']\n").unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].picks, Some(Span(2, 3)));
        assert_eq!(p[0].entries[0], Entry { form: "AmmoMicroFusionCell".into(), count: Span(20, 40), chance: 60.0 });
        assert_eq!(p[0].entries[1].chance, 100.0);
        assert!(parse("[a]\n").is_err());
        assert!(parse("items = ['Stimpak']\n").is_err());
        assert!(parse("[a]\nitems = ['Stimpak 5-2']\n").is_err());
        assert!(parse("[a]\nitems = ['Stimpak 120%']\n").is_err());
    }

    #[test]
    fn a_preset_names_the_containers_it_fills() {
        let p = parse("[trails]\ncontainers = ['MPtrailscontainer', 'MPcache']\nitems = ['Stimpak 1']\n[plain]\nitems = ['Stimpak 1']\n").unwrap();
        assert_eq!(p[0].containers, vec!["MPtrailscontainer".to_string(), "MPcache".to_string()]);
        assert!(p[1].containers.is_empty());
        assert_eq!(parse("[a]\ncontainers = 'MPtrails'\nitems = ['Stimpak 1']\n").unwrap()[0].containers, vec!["MPtrails".to_string()]);
        assert!(parse("[a]\ncontainers = ['MP trails']\nitems = ['Stimpak 1']\n").is_err());
    }

    #[test]
    fn picks_draw_distinct_lines_and_chances_hold() {
        let p = parse("[a]\npicks = 2\nitems = ['A 1', 'B 1', 'C 1']\n").unwrap();
        let mut rng = Rng::seeded(7);
        for _ in 0..50 {
            let got = roll(&p[0], &mut rng);
            assert_eq!(got.len(), 2);
            assert_ne!(got[0].0, got[1].0);
        }
        let p = parse("[b]\nitems = ['A 1 0%', 'B 3-3']\n").unwrap();
        assert_eq!(roll(&p[0], &mut rng), vec![("B", 3)]);
    }
}
