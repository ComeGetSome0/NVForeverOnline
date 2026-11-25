//! The player layer's guard (`fnv_game::players`, docs/design/online-server.md §5.4):
//! the server-side crates name `FormId::PLAYER_REF` no more often than
//! `player_ref_counts.txt` allows, file by file. Code that means "a player" asks
//! `Game::is_player` or `Game::players` instead. A count that went down is lowered in the
//! list in the same change, so the list never allows more than the code has.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const LIST: &str = include_str!("player_ref_counts.txt");
/// The crates the list covers, from the workspace root.
const CRATES: [&str; 3] = ["crates/fnv-game/src", "crates/fnv-ai/src", "crates/fnv-sim/src"];

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            rust_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// `PLAYER_REF` uses per file, by path from the workspace root with `/`.
pub fn counts(root: &Path) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for c in CRATES {
        let mut files = Vec::new();
        rust_files(&root.join(c), &mut files);
        for f in files {
            let n = std::fs::read_to_string(&f).unwrap().matches("PLAYER_REF").count();
            if n > 0 {
                let rel = f.strip_prefix(root).unwrap().to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/");
                out.insert(rel, n);
            }
        }
    }
    out
}

#[test]
fn the_server_side_crates_name_player_ref_no_more_than_the_list_allows() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let allowed: BTreeMap<String, usize> = LIST
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(|l| {
            let (path, n) = l.rsplit_once(' ').unwrap();
            (path.trim().to_string(), n.parse().unwrap())
        })
        .collect();
    let now = counts(&root);
    let mut more = Vec::new();
    let mut fewer = Vec::new();
    for (path, &n) in &now {
        match allowed.get(path) {
            Some(&a) if n > a => more.push(format!("{path}: {n}, the list allows {a}")),
            Some(&a) if n < a => fewer.push(format!("{path}: {n}, lower the list's {a}")),
            None => more.push(format!("{path}: {n}, not in the list")),
            _ => {}
        }
    }
    for (path, &a) in &allowed {
        if !now.contains_key(path) {
            fewer.push(format!("{path}: 0, take it out of the list (was {a})"));
        }
    }
    assert!(more.is_empty(), "PLAYER_REF named more often (ask Game::is_player or Game::players; fnv_game::players):\n{}", more.join("\n"));
    assert!(fewer.is_empty(), "PLAYER_REF named less often: lower tests/player_ref_counts.txt:\n{}", fewer.join("\n"));
}
