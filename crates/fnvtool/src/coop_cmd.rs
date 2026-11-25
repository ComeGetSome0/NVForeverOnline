//! `fnvtool coop`: co-op data checks (private fork). `coop uniques` lists a load order's
//! unique quest rewards (`fnv_game::coop_uniques`, shared-progression plan §4.1): the
//! items, perks and spells only one quest gives, with that quest. The game computes the
//! same list itself at load, so the list is for reading, not a file the game needs.

use anyhow::Context;
use clap::Subcommand;
use fnv_game::coop_uniques::{compute, Uniques};
use fnv_game::GameData;
use fnv_sim::{FormId, FormStore, RefTable};
use serde_json::{json, Value};

#[derive(Subcommand)]
pub enum CoopCmd {
    /// The unique quest rewards of a load order: plugin, editor ID and quest of each item,
    /// perk and spell that only one quest's scripts give (fnv.coop.uniques/1).
    Uniques {
        #[command(flatten)]
        a: crate::script_cmd::ScriptArgs,
    },
    /// The quests' prerequisites for joint progression as the game reads them from the
    /// starting dialogue lines (`fnv_game::coop_prereqs`, plan §3.3), for review
    /// (fnv.coop.prereqs/1).
    Prereqs {
        #[command(flatten)]
        a: crate::script_cmd::ScriptArgs,
    },
    /// The official masters' start-game-enabled quests, for an online server's keep list
    /// (`nvforever --server --keep-quests`, docs/design/online-server.md §4, decision D2):
    /// each with what tells a system quest from a story one (fnv.coop.online-quests/1).
    OnlineQuests {
        #[command(flatten)]
        a: crate::script_cmd::ScriptArgs,
    },
}

/// The official masters (as nvforever's `MASTERS`).
const MASTERS: [&str; 10] = [
    "FalloutNV.esm",
    "DeadMoney.esm",
    "HonestHearts.esm",
    "OldWorldBlues.esm",
    "LonesomeRoad.esm",
    "GunRunnersArsenal.esm",
    "ClassicPack.esm",
    "MercenaryPack.esm",
    "TribalPack.esm",
    "CaravanPack.esm",
];

/// One row per start-game-enabled quest of the official masters, by plugin then editor
/// ID. `kind` is a first sorting for the owner's review, not a rule [design]: a quest with
/// objectives (what the Pip-Boy's quest list shows) is `story`; one without but with
/// dialogue lines is `dialogue` (generic talk, vendors, companions, radio); with neither,
/// `script`. The record's name does not tell them apart: system quests have one too
/// [observed: `RadioNewVegas` "Radio New Vegas", `VNPCFollowers` "NV Followers quest"].
pub fn online_quest_rows(data: &GameData) -> Vec<Value> {
    let masters: Vec<usize> = data.load_order.iter().enumerate().filter(|(_, p)| MASTERS.iter().any(|m| m.eq_ignore_ascii_case(p))).map(|(i, _)| i).collect();
    let mut lines: std::collections::HashMap<FormId, usize> = std::collections::HashMap::new();
    for d in data.infos.values() {
        if let Some(q) = d.quest {
            *lines.entry(q).or_default() += 1;
        }
    }
    let mut rows: Vec<(usize, String, Value)> = data
        .quests
        .values()
        .filter(|q| q.start_enabled() && masters.contains(&((q.form.0 >> 24) as usize)))
        .map(|q| {
            let plugin = (q.form.0 >> 24) as usize;
            let edid = q.edid.clone().unwrap_or_default();
            let n = lines.get(&q.form).copied().unwrap_or(0);
            let kind = if !q.objectives.is_empty() { "story" } else if n > 0 { "dialogue" } else { "script" };
            let row = json!({
                "plugin": data.load_order.get(plugin),
                "edid": edid,
                "form": format!("{:08X}", q.form.0),
                "name": q.name,
                "kind": kind,
                "script": q.script.is_some(),
                "stages": q.stages.len(),
                "objectives": q.objectives.len(),
                "dialogue_lines": n,
            });
            (plugin, edid, row)
        })
        .collect();
    rows.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    rows.into_iter().map(|(_, _, v)| v).collect()
}

/// The load order's data, as the game builds it.
fn load(a: &crate::script_cmd::ScriptArgs) -> anyhow::Result<(GameData, FormStore, RefTable, Vec<String>)> {
    let tp = crate::script_cmd::table_path(a);
    let ftext = std::fs::read_to_string(&tp).with_context(|| tp.display().to_string())?;
    let fjson: Value = serde_json::from_str(&ftext).with_context(|| tp.display().to_string())?;
    let table = fnv_script::FunctionTable::load(&tp).with_context(|| tp.display().to_string())?;
    let plugins = crate::esm_cmd::open_load_order(&a.lo)?;
    let lo = fnv_esm::LoadOrder::new(&plugins)?;
    let schema = fnv_esm::Schema::load_dir(&a.schema)?;
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &fjson, &refs);
    Ok((data, forms, refs, plugins.iter().map(|p| p.name.clone()).collect()))
}

/// One row per quest whose ways in ask something, by editor ID.
pub fn prereq_rows(data: &GameData, p: &fnv_game::coop_prereqs::Prereqs) -> Vec<Value> {
    use fnv_game::coop_prereqs::Need;
    let edid = |f: FormId| data.edid_of.get(&f).cloned().unwrap_or_else(|| format!("{:08X}", f.0));
    let need = |n: &Need| match n {
        Need::StageDone { quest, stage } => format!("{} stage {stage} done", edid(*quest)),
        Need::StageAtLeast { quest, stage } => format!("{} at stage {stage}+", edid(*quest)),
        Need::Completed { quest } => format!("{} completed", edid(*quest)),
    };
    let mut rows: Vec<(String, Value)> = p
        .ways
        .iter()
        .map(|(q, ways)| {
            let ways: Vec<Vec<String>> = ways.iter().map(|w| w.iter().map(|g| g.iter().map(need).collect::<Vec<_>>().join(" or ")).collect()).collect();
            (edid(*q), json!({"quest": edid(*q), "form": format!("{:08X}", q.0), "ways": ways}))
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows.into_iter().map(|(_, v)| v).collect()
}

/// One row per unique, by kind, then quest, then form.
pub fn rows(data: &GameData, u: &Uniques) -> Vec<Value> {
    let plugin = |f: FormId| data.load_order.get((f.0 >> 24) as usize).cloned().unwrap_or_default();
    let edid = |f: FormId| data.edid_of.get(&f).cloned().unwrap_or_default();
    let mut list: Vec<_> = u.by_form.iter().map(|(f, (k, q))| (*k, edid(*q), *f, *q)).collect();
    list.sort();
    list.into_iter()
        .map(|(k, _, f, q)| {
            json!({
                "kind": k.label(),
                "plugin": plugin(f),
                "edid": edid(f),
                "form": format!("{:08X}", f.0),
                "name": data.full_names.get(&f),
                "quest": edid(q),
                "quest_plugin": plugin(q),
                "quest_form": format!("{:08X}", q.0),
                "companion": u.is_companion_perk(f),
            })
        })
        .collect()
}

pub fn run(cmd: CoopCmd) -> anyhow::Result<Value> {
    match cmd {
        CoopCmd::Prereqs { a } => {
            let t0 = std::time::Instant::now();
            let (data, _, _, plugins) = load(&a)?;
            let p = fnv_game::coop_prereqs::compute(&data);
            Ok(json!({
                "schema": "fnv.coop.prereqs/1",
                "load_order": plugins,
                "summary": {"asking": p.ways.len(), "open": p.open.len()},
                "quests": prereq_rows(&data, &p),
                "seconds": (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0,
            }))
        }
        CoopCmd::OnlineQuests { a } => {
            let t0 = std::time::Instant::now();
            let (data, _, _, plugins) = load(&a)?;
            let rows = online_quest_rows(&data);
            let count = |k: &str| rows.iter().filter(|r| r["kind"] == k).count();
            Ok(json!({
                "schema": "fnv.coop.online-quests/1",
                "load_order": plugins,
                "summary": {"quests": rows.len(), "story": count("story"), "dialogue": count("dialogue"), "script": count("script")},
                "quests": rows,
                "seconds": (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0,
            }))
        }
        CoopCmd::Uniques { a } => {
            let t0 = std::time::Instant::now();
            let (data, forms, refs, plugins) = load(&a)?;
            let u = compute(&data, &forms, &refs);
            let count = |k: fnv_game::coop_uniques::Kind| u.by_form.values().filter(|(x, _)| *x == k).count();
            use fnv_game::coop_uniques::Kind;
            Ok(json!({
                "schema": "fnv.coop.uniques/1",
                "load_order": plugins,
                "summary": {"items": count(Kind::Item), "perks": count(Kind::Perk), "spells": count(Kind::Spell)},
                "uniques": rows(&data, &u),
                "seconds": (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0,
            }))
        }
    }
}
