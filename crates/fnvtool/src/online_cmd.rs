//! `fnvtool online`: the online server's data checks (private fork). `online quests` lists the
//! official masters' start-game-enabled quests for a server's keep list
//! (docs/design/online-server.md §4, D2). `online migrate <home>` converts an NVForever home
//! from the names of the builds before online stage 9 (§26.58; one-shot, as
//! `fnv_save::rename_migration`).

use anyhow::Context;
use clap::Subcommand;
use fnv_game::GameData;
use fnv_sim::{FormId, FormStore, RefTable};
use serde_json::{json, Value};

#[derive(Subcommand)]
pub enum OnlineCmd {
    /// The official masters' start-game-enabled quests, for an online server's keep list
    /// (`nvforever --server --keep-quests`, docs/design/online-server.md §4, decision D2):
    /// each with what tells a system quest from a story one (fnv.online.quests/1).
    Quests {
        #[command(flatten)]
        a: crate::script_cmd::ScriptArgs,
    },
    /// Convert an NVForever home (its folder: saves, settings, session token) from the names
    /// of the builds before online stage 9, once (the game does the same at its start). The
    /// old saves are kept in `saves/before-online-rename`. A server's database converts when
    /// the server opens it (schema 11, a copy kept beside it).
    Migrate {
        /// The home folder (`NVFOREVER_HOME`, e.g. a test build's `home-player`).
        home: std::path::PathBuf,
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

pub fn run(cmd: OnlineCmd) -> anyhow::Result<Value> {
    match cmd {
        OnlineCmd::Migrate { home } => {
            anyhow::ensure!(home.is_dir(), "{} is not a folder", home.display());
            let r = fnv_save::rename_migration::migrate_home(&home);
            Ok(json!({
                "home": home.display().to_string(),
                "saves_converted": r.converted.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
                "saves_already_new": r.kept,
                "notes": r.notes,
                "failed": r.failed.iter().map(|(p, e)| json!({"file": p.display().to_string(), "why": e})).collect::<Vec<_>>(),
            }))
        }
        OnlineCmd::Quests { a } => {
            let t0 = std::time::Instant::now();
            let (data, _, _, plugins) = load(&a)?;
            let rows = online_quest_rows(&data);
            let count = |k: &str| rows.iter().filter(|r| r["kind"] == k).count();
            Ok(json!({
                "schema": "fnv.online.quests/1",
                "load_order": plugins,
                "summary": {"quests": rows.len(), "story": count("story"), "dialogue": count("dialogue"), "script": count("script")},
                "quests": rows,
                "seconds": (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0,
            }))
        }
    }
}
