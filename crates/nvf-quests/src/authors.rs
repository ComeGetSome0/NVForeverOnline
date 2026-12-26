//! Who may put quests on a server: `quest-authors.toml`, beside the server's scripts folder.
//! Each author has a key of their own, so one can be taken back and the others stay. The file
//! is read again at each request: a change counts at once. The server's console writes it
//! (`quests add`, `quests remove`, `quests restarts`); its owner may edit it by hand too.

use crate::folder::put;
use crate::wire;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The file's name.
pub const FILE: &str = "quest-authors.toml";
/// The shortest key taken.
pub const KEY_LEAST: usize = 20;
const NAME_MOST: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Author {
    pub name: String,
    pub key: String,
    /// May have the server restart for the quests' new lines (the players are warned first).
    pub restart: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Authors {
    pub author: Vec<Author>,
}

/// A new key: 24 bytes from the system, in letters.
pub fn new_key() -> Result<String, String> {
    let mut b = [0u8; 24];
    getrandom::fill(&mut b).map_err(|e| format!("no random numbers from the system: {e}"))?;
    Ok(format!("nvq-{}", fnv_util::sha256::to_hex(&b)))
}

fn same(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

impl Authors {
    /// The authors of `path`; none when there is no such file.
    pub fn read(path: &Path) -> Result<Authors, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Authors::default()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        // The parser's own words quote the line at fault, which may be a key.
        toml::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| format!("{}: not written as it should be ([[author]], name, key, restart)", path.display()))
    }

    pub fn write(&self, path: &Path) -> Result<(), String> {
        let text = format!(
            "# Who may put quests on this server with nvf-editor.exe (online-server.md §26.263).\n# Each author's own key: give it to that author alone. A row taken out is a key taken back,\n# at once. The console writes this file: quests add <name>, quests remove <name>,\n# quests restarts <name> on|off.\n\n{}",
            toml::to_string(self).map_err(|e| e.to_string())?
        );
        put(path, text.as_bytes())
    }

    pub fn named(&self, name: &str) -> Option<&Author> {
        self.author.iter().find(|a| same(&a.name, name))
    }

    /// The author whose key has the id `id` ([`wire::key_id`]).
    pub fn of_key(&self, id: &str) -> Option<&Author> {
        self.author.iter().find(|a| a.key.trim().len() >= KEY_LEAST && wire::key_id(a.key.trim()) == id)
    }

    /// A new author with a new key.
    pub fn add(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > NAME_MOST || name.chars().any(char::is_control) {
            return Err(format!("a name of 1 to {NAME_MOST} letters"));
        }
        if self.named(name).is_some() {
            return Err(format!("{name} has a key already (quests remove {name} takes it back)"));
        }
        self.author.push(Author { name: name.into(), key: new_key()?, restart: false });
        Ok(())
    }

    /// Whether there was one.
    pub fn remove(&mut self, name: &str) -> bool {
        let n = self.author.len();
        self.author.retain(|a| !same(&a.name, name));
        self.author.len() < n
    }

    /// Whether there is one.
    pub fn set_restart(&mut self, name: &str, on: bool) -> bool {
        match self.author.iter_mut().find(|a| same(&a.name, name)) {
            Some(a) => {
                a.restart = on;
                true
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_author_gets_a_key_and_loses_it() {
        let path = std::env::temp_dir().join(format!("nvf-quests-authors-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut a = Authors::read(&path).unwrap();
        a.add("Анна").unwrap();
        a.add("Bob").unwrap();
        assert!(a.add("анна").is_err() && a.add(" ").is_err());
        assert!(a.set_restart("bob", true) && !a.set_restart("Carl", true));
        a.write(&path).unwrap();
        let mut a = Authors::read(&path).unwrap();
        let (anna, bob) = (a.author[0].clone(), a.author[1].clone());
        assert_ne!(anna.key, bob.key);
        assert!(bob.restart && !anna.restart);
        assert_eq!(a.of_key(&wire::key_id(&anna.key)).unwrap().name, "Анна");
        assert!(a.remove("АННА") && !a.remove("Анна"));
        assert!(a.of_key(&wire::key_id(&anna.key)).is_none() && a.of_key(&wire::key_id(&bob.key)).is_some());
        // A key too short to be one is nobody's, and a broken file does not show its keys.
        a.author.push(Author { name: "C".into(), key: "short".into(), restart: true });
        assert!(a.of_key(&wire::key_id("short")).is_none());
        std::fs::write(&path, "[[author]]\nkey = \"secret-secret").unwrap();
        assert!(!Authors::read(&path).unwrap_err().contains("secret"));
        let _ = std::fs::remove_file(&path);
    }
}
