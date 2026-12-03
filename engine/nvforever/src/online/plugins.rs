//! The plugins a player's game loads against the server's (private fork,
//! docs/design/online-server.md §26.6). Every FormID on the wire is a load-order one, so a
//! game with other plugins, or the same ones in another order, names other things by the
//! same numbers: it is refused at the log-in, with what to change in words.
//!
//! - **The client** sends its list ([`list`]: each plugin's file name and its header's
//!   record count, in load order) in parts (`nvf_coop::repl::Account::PluginsPart`) before
//!   its log-in, on the same ordered stream.
//! - **The server** compares it with its own ([`differs`]) and answers the log-in or the
//!   registration of a game whose list differs, or that sent none, with why
//!   (`online::accounts`). Names are compared without case. The record count, which shows
//!   another version of the same file, is compared for mods only: the game's own masters
//!   differ between languages and shops [hypothesis: their counts may too, so they are not
//!   looked at].
//!
//! A forged list passes: this keeps honest games from playing on a world they misread; the
//! server's own checks are against its own data whatever the client says.

/// One plugin: its file name and the record count its header gives.
pub type Entry = (String, i32);

/// The plugins of a load order, as sent.
pub fn list(lo: &fnv_esm::LoadOrder<'_>) -> Vec<Entry> {
    lo.plugins.iter().map(|p| (p.name.clone(), p.header.num_records)).collect()
}

/// The most plugins a list may name (FormIDs have one byte for it).
const MOST: usize = 255;
/// The most bytes of a refusal (`repl::ACCOUNT_TEXT_MAX`).
const WORDS: usize = nvf_coop::repl::ACCOUNT_TEXT_MAX;

/// The game's own files, whose record counts are not compared (module notes).
const OFFICIAL: [&str; 10] = [
    "falloutnv.esm",
    "deadmoney.esm",
    "honesthearts.esm",
    "oldworldblues.esm",
    "lonesomeroad.esm",
    "gunrunnersarsenal.esm",
    "caravanpack.esm",
    "classicpack.esm",
    "mercenarypack.esm",
    "tribalpack.esm",
];

/// A list as bytes, and back (`None`: no list, or too long a one).
pub fn to_bytes(l: &[Entry]) -> Vec<u8> {
    serde_json::to_vec(l).unwrap_or_default()
}

pub fn from_bytes(b: &[u8]) -> Option<Vec<Entry>> {
    serde_json::from_slice::<Vec<Entry>>(b).ok().filter(|l| l.len() <= MOST)
}

/// `names` in a few words: the first ones, and how many more.
fn some(names: &[&str]) -> String {
    let shown: Vec<String> = names.iter().take(2).map(|n| n.chars().take(40).collect()).collect();
    match names.len().saturating_sub(2) {
        0 => shown.join(", "),
        n => format!("{} and {n} more", shown.join(", ")),
    }
}

/// How `theirs` differs from `ours`, in words for the player; `None`: the same.
pub fn differs(ours: &[Entry], theirs: &[Entry]) -> Option<String> {
    let low = |l: &[Entry]| l.iter().map(|e| e.0.to_lowercase()).collect::<Vec<_>>();
    let (a, b) = (low(ours), low(theirs));
    let missing: Vec<&str> = ours.iter().zip(&a).filter(|(_, n)| !b.contains(n)).map(|(e, _)| e.0.as_str()).collect();
    let extra: Vec<&str> = theirs.iter().zip(&b).filter(|(_, n)| !a.contains(n)).map(|(e, _)| e.0.as_str()).collect();
    let mut words = Vec::new();
    if !missing.is_empty() {
        words.push(format!("turn on {}", some(&missing)));
    }
    if !extra.is_empty() {
        words.push(format!("turn off {}", some(&extra)));
    }
    if words.is_empty() {
        if a != b {
            let i = a.iter().zip(&b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            words.push(match ours.get(i) {
                Some(e) => format!("load order: {} must be number {}", some(&[e.0.as_str()]), i + 1),
                None => "a plugin is listed twice".into(),
            });
        } else {
            let other: Vec<&str> = ours.iter().zip(theirs).filter(|(x, y)| x.1 != y.1 && !OFFICIAL.contains(&x.0.to_lowercase().as_str())).map(|(x, _)| x.0.as_str()).collect();
            if other.is_empty() {
                return None;
            }
            words.push(format!("another version of {}", some(&other)));
        }
    }
    let mut line = format!("your plugins are not the server's: {}", words.join("; "));
    while line.len() > WORDS {
        line.pop();
    }
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(names: &[(&str, i32)]) -> Vec<Entry> {
        names.iter().map(|(n, c)| (n.to_string(), *c)).collect()
    }

    #[test]
    fn the_same_plugins_pass_whatever_the_case() {
        let ours = l(&[("FalloutNV.esm", 10), ("Mod.esp", 3)]);
        assert_eq!(differs(&ours, &l(&[("falloutnv.ESM", 11), ("mod.esp", 3)])), None, "a localised master passes");
        assert_eq!(from_bytes(&to_bytes(&ours)), Some(ours));
        assert_eq!(from_bytes(b"not a list"), None);
    }

    #[test]
    fn what_differs_is_said_in_words() {
        let ours = l(&[("FalloutNV.esm", 10), ("DeadMoney.esm", 4), ("Mod.esp", 3)]);
        let say = |theirs: &[(&str, i32)]| differs(&ours, &l(theirs)).unwrap();
        assert!(say(&[("FalloutNV.esm", 10), ("Mod.esp", 3)]).contains("turn on DeadMoney.esm"));
        let both = say(&[("FalloutNV.esm", 10), ("DeadMoney.esm", 4), ("Other.esp", 3)]);
        assert!(both.contains("turn on Mod.esp") && both.contains("turn off Other.esp"), "{both}");
        assert!(say(&[("FalloutNV.esm", 10), ("Mod.esp", 3), ("DeadMoney.esm", 4)]).contains("DeadMoney.esm must be number 2"));
        assert!(say(&[("FalloutNV.esm", 10), ("DeadMoney.esm", 4), ("Mod.esp", 5)]).contains("another version of Mod.esp"));
    }

    #[test]
    fn a_refusal_fits_its_message() {
        let long: String = "й".repeat(200);
        let ours: Vec<Entry> = (0..9).map(|i| (format!("{long}{i}.esp"), 1)).collect();
        let theirs: Vec<Entry> = (0..9).map(|i| (format!("{long}x{i}.esp"), 1)).collect();
        let why = differs(&ours, &theirs).unwrap();
        assert!(why.len() <= WORDS);
        let m = nvf_coop::repl::Account::Answer { name: String::new(), why: why.clone() };
        assert_eq!(nvf_coop::repl::unpack_account(&nvf_coop::repl::pack_account(&m)), Some(m));
    }
}
