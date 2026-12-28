//! The terms on which a thing is taken by players (docs/design/online-server.md §26.288):
//! who may, whether a party takes it together, and how long until it can be taken again.
//! They are of no quest in particular: a file that has them keeps them among its own fields
//! (`#[serde(flatten)]`), and the server's Lua reads them there
//! (`tools/online/server/scripts/quests/lib/terms.luau`).

use serde::{Deserialize, Serialize};

/// [`Terms::faction`]: of any players' faction.
pub const ANY_FACTION: &str = "*";
/// The most players a server may let into a party (`repl::PARTY_MAX` in engine/nvf-net).
pub const GROUP_MAX: i64 = 16;
/// The players a party's quest asks for unless its author says otherwise [design].
pub const GROUP_MIN: i64 = 2;

fn is_zero(n: &i64) -> bool {
    *n == 0
}
fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Terms {
    /// The least level.
    #[serde(skip_serializing_if = "is_zero")]
    pub level: i64,
    /// A quest done before.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub after: String,
    /// The players' faction one has to be of: its name, or [`ANY_FACTION`]; empty: none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub faction: String,
    /// Seconds before it can be taken again; none: once.
    #[serde(skip_serializing_if = "is_zero")]
    pub cooldown: i64,
    /// They run for everyone on the server, from the taking on and anew from the end: not only for who did it.
    #[serde(skip_serializing_if = "is_false")]
    pub cooldown_shared: bool,
    /// A party takes it together, and so many of them at least.
    #[serde(skip_serializing_if = "is_false")]
    pub group: bool,
    /// 0 in a file written by hand: [`GROUP_MIN`].
    #[serde(skip_serializing_if = "is_zero")]
    pub group_min: i64,
}

impl Terms {
    /// Put in order what follows from the rest.
    pub fn settle(&mut self) {
        if self.cooldown == 0 {
            self.cooldown_shared = false;
        }
        self.group_min = match self.group {
            true if self.group_min <= 0 => GROUP_MIN,
            true => self.group_min.min(GROUP_MAX),
            false => 0,
        };
    }

    /// Whether `faction` can be one's name, as the server takes them
    /// (`factions::clean_name`), or says none or any.
    pub fn good_faction(&self) -> bool {
        let f = self.faction.as_str();
        let first = f.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
        f.is_empty() || f == ANY_FACTION || (first && (3..=24).contains(&f.len()) && !f.ends_with(' ') && !f.contains("  ") && f.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-' | '\'' | '.')))
    }

    /// Whether the numbers can be what they are of.
    pub fn fits(&self) -> bool {
        let number = |n: i64| (0..=1_000_000_000).contains(&n);
        number(self.level) && number(self.cooldown) && (0..=GROUP_MAX).contains(&self.group_min)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_follow_from_each_other() {
        let mut t = Terms { cooldown_shared: true, group: true, ..Default::default() };
        t.settle();
        assert_eq!((t.cooldown_shared, t.group_min), (false, GROUP_MIN));
        t.group_min = 1;
        t.settle();
        assert_eq!(t.group_min, 1, "one alone may take it too");
        t.group = false;
        t.settle();
        assert_eq!(t, Terms::default());
    }

    #[test]
    fn a_faction_s_name() {
        let good = |f: &str| Terms { faction: f.into(), ..Default::default() }.good_faction();
        assert!(good("") && good("*") && good("Desert Rangers") && good("7th Co."));
        assert!(!good("ab") && !good(" abc") && !good("a  bc") && !good("abc ") && !good("Рейнджеры") && !good(&"a".repeat(25)));
    }
}
