//! The settings page on an online server (docs/design/online-server.md §26.163): the
//! server's rules taken, the rows an online game has no use for hidden, the Debug tab and
//! the console an admin's alone. Which row is which: `nvf_settings_layout::online`.
//!
//! - **The server's word** ([`set_word`]): nvforever's `online` says it, on a server from its
//!   `server.toml` `[settings]` at the start, in a player's game from what the server sent
//!   (`repl::Effect::Setting`) while it plays there, and none off a server.
//! - **Taken** ([`sync`], each frame): while there is a word, every rule row takes the
//!   server's value (the one it names, else `SERVER_DEFAULTS`', else the row's state before
//!   the INI was read: the original's), and every hidden row its forced value or the
//!   original's. The player's own values stay in the INI (`settings::keep_in_ini`): a write
//!   of the INI meanwhile (another row changed) keeps them, and they are back once the game
//!   leaves the server.
//! - **The page** (`settings::Settings::disabled_status`, `hidden`; `settings_view`): a rule
//!   is greyed, "Set by the server"; a hidden row is not shown, nor is a Debug row to a
//!   player who is not an admin. Greyed rows are not changed by the page, Defaults included.
//! - **The console** ([`console_allowed`]): on a server only an admin opens it.
//!
//! Log: `online settings: ...`.

use bevy::prelude::*;
use nvf_settings_layout::online::{online, server_default, Online};
#[cfg(not(test))]
use std::sync::Mutex;

/// The server's word for this game (module notes).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Word {
    /// The rules the server's settings name: (row key, its value as the INI keeps it).
    pub rows: Vec<(String, String)>,
    /// Whether this game's player is the server's admin (the server itself counts as one).
    pub admin: bool,
}

#[cfg(not(test))]
static WORD: Mutex<Option<Word>> = Mutex::new(None);

#[cfg(not(test))]
fn with<T>(f: impl FnOnce(&mut Option<Word>) -> T) -> T {
    let mut g = WORD.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut g)
}

// A test's word is its thread's: the other tests, running beside it, see none.
#[cfg(test)]
thread_local! {
    static WORD: std::cell::RefCell<Option<Word>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn with<T>(f: impl FnOnce(&mut Option<Word>) -> T) -> T {
    WORD.with(|w| f(&mut w.borrow_mut()))
}

/// The server's word, or none off a server (nvforever's `online`).
pub fn set_word(word: Option<Word>) {
    with(|w| {
        if *w != word {
            match &word {
                Some(n) => info!("online settings: the server's word: {} rule(s) named, admin {}", n.rows.len(), if n.admin { "yes" } else { "no" }),
                None => info!("online settings: off the server: every row is this game's own again"),
            }
        }
        *w = word;
    });
}

/// The server's word, if this game plays on one.
pub fn word() -> Option<Word> {
    with(|w| w.clone())
}

/// Whether this game plays on a server whose word it holds.
fn on_server() -> bool {
    with(|w| w.is_some())
}

fn admin() -> bool {
    with(|w| w.as_ref().is_some_and(|w| w.admin))
}

/// On a server: whether this game's player is its admin; `None` off a server (the fast
/// travel's rule and the World Map's markers, `crate::pipboy::data`, §26.208).
pub fn role() -> Option<bool> {
    with(|w| w.as_ref().map(|w| w.admin))
}

/// Why row `key` cannot be changed now, on a server (module notes); `None`: it can, or off
/// a server.
pub fn status(key: &str) -> Option<&'static str> {
    if !on_server() {
        return None;
    }
    match online(key) {
        Online::Server => Some("Set by the server"),
        Online::Hidden => Some("Not used online"),
        Online::Admin if !admin() => Some("Admins only"),
        _ => None,
    }
}

/// Whether row `key` (a Controls row by its table name, `controls:bind:Console`) is hidden
/// now (module notes).
pub fn hidden(key: &str) -> bool {
    on_server()
        && match online(key) {
            Online::Hidden => true,
            Online::Admin => !admin(),
            Online::Server | Online::Own => false,
        }
}

/// Whether the console opens: off a server always, on one for an admin alone [design: the
/// owner, 2026-12-17].
pub fn console_allowed() -> bool {
    with(|w| w.as_ref().is_none_or(|w| w.admin))
}

/// What [`sync`] took: the word, and the rows it set with the player's own value of each
/// (the INI's) and whether it asked the INI to keep that value.
#[derive(Resource, Default)]
pub struct Taken {
    word: Option<Word>,
    own: Vec<(usize, String, bool)>,
}

/// The value row `key` takes from `word` (module notes): the one the server's settings name
/// (a rule's), else its default on a server, else `None`: the original's.
fn value_of(word: &Word, key: &str) -> Option<String> {
    let named = (online(key) == Online::Server).then(|| word.rows.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())).flatten();
    named.or_else(|| server_default(key).map(str::to_string))
}

/// Take the server's word, or give the rows back when it changed or ended (module notes);
/// each frame.
pub fn sync(world: &mut World) {
    let now = word();
    if world.get_resource::<Taken>().is_some_and(|t| t.word == now) {
        return;
    }
    if world.get_resource::<crate::settings::Settings>().is_none() {
        return;
    }
    // The player's own values back first: a new word is taken over them.
    let own = world.get_resource_mut::<Taken>().map(|mut t| std::mem::take(&mut t.own)).unwrap_or_default();
    for (i, text, kept) in &own {
        crate::settings::set_quiet(world, *i, text);
        if *kept {
            crate::settings::unkeep(world, *i);
        }
    }
    if !own.is_empty() {
        info!("online settings: {} row(s) back to this game's own", own.len());
    }
    let mut taken = Vec::new();
    if let Some(word) = &now {
        let keys: Vec<(usize, &'static str)> = world.resource::<crate::settings::Settings>().list().iter().enumerate().map(|(i, s)| (i, s.key)).collect();
        let (mut rules, mut hidden, mut set) = (0, 0, Vec::new());
        for (i, key) in keys {
            match online(key) {
                Online::Server => rules += 1,
                Online::Hidden => hidden += 1,
                Online::Admin | Online::Own => continue,
            }
            let Some(mine) = crate::settings::text_now(world, i) else { continue };
            let Some(want) = value_of(word, key).or_else(|| crate::settings::start_text(world, i)) else { continue };
            let kept = crate::settings::keep_in_ini(world, i, mine.clone());
            if want != mine {
                if crate::settings::set_quiet(world, i, &want) {
                    set.push(format!("{key} {want}"));
                } else {
                    warn!("online settings: {key}: {want:?} is not one of its values; left as it was");
                }
            }
            taken.push((i, mine, kept));
        }
        info!("online settings: the server's word taken: {rules} rule(s), {hidden} hidden row(s), {} changed here{}", set.len(), if set.is_empty() { String::new() } else { format!(": {}", set.join(", ")) });
    }
    world.insert_resource(Taken { word: now, own: taken });
}

/// The rules a server's `server.toml` `[settings]` names, checked (nvforever's
/// `server_config`): each a rule's key (`nvf_settings_layout::online::SERVER`) once; the
/// values are checked when the server takes them ([`sync`]: a value not the row's is
/// logged and left).
pub fn rows_from(keys: &[(String, String)]) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (key, value) in keys {
        match online(key) {
            Online::Server => {}
            Online::Hidden => return Err(format!("[settings] {key:?} is not used online (nvf_settings_layout::online::HIDDEN)")),
            _ => return Err(format!("[settings] {key:?} is not one of the server's rules (nvf_settings_layout::online::SERVER)")),
        }
        if out.iter().any(|(k, _)| k == key) {
            return Err(format!("[settings] {key:?} twice"));
        }
        out.push((key.clone(), value.trim().to_string()));
    }
    Ok(out)
}

/// The plugin: [`sync`] each frame.
pub struct OnlineSettingsPlugin;

impl Plugin for OnlineSettingsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, sync);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{add_setting, apply_stored, Setting, Settings};

    #[derive(Resource, Default)]
    struct Rows {
        sprint: bool,
        run_ap: bool,
        fov: bool,
        autosave: bool,
    }

    fn row(key: &'static str, get: fn(&World) -> bool, set: fn(&mut World, bool)) -> Setting {
        Setting { key, group: "Test", label: key, note: "", switches: "", get, set, slider: None }
    }

    fn app() -> App {
        let mut app = App::new();
        app.init_resource::<Rows>().init_resource::<Settings>();
        add_setting(&mut app, row("sprint", |w| w.resource::<Rows>().sprint, |w, on| w.resource_mut::<Rows>().sprint = on));
        add_setting(&mut app, row("tweak-run-ap-cost", |w| w.resource::<Rows>().run_ap, |w, on| w.resource_mut::<Rows>().run_ap = on));
        add_setting(&mut app, row("field-of-view", |w| w.resource::<Rows>().fov, |w, on| w.resource_mut::<Rows>().fov = on));
        add_setting(&mut app, row("autosave-travel", |w| w.resource::<Rows>().autosave, |w, on| w.resource_mut::<Rows>().autosave = on));
        apply_stored(app.world_mut());
        app
    }

    /// One test for the word's whole life: it is a process-wide state.
    #[test]
    fn the_servers_word_is_taken_and_given_back() {
        let mut app = app();
        let w = app.world_mut();
        {
            let mut r = w.resource_mut::<Rows>();
            (r.sprint, r.run_ap, r.fov, r.autosave) = (false, true, true, true);
        }
        set_word(Some(Word { rows: vec![("tweak-run-ap-cost".into(), "0".into())], admin: false }));
        sync(w);
        let r = w.resource::<Rows>();
        assert_eq!((r.sprint, r.run_ap, r.fov, r.autosave), (true, false, true, false), "sprint on for everyone, the named rule, own FOV, autosave the original's");
        assert_eq!(status("tweak-run-ap-cost"), Some("Set by the server"));
        assert!(hidden("autosave-travel") && hidden("controls:bind:Console") && hidden("god-mode"));
        assert!(!hidden("field-of-view") && !console_allowed());
        let kept = &w.resource::<crate::settings::KeptRows>().0;
        assert_eq!(kept.len(), 3, "the INI keeps the player's own: {kept:?}");
        set_word(None);
        sync(w);
        let r = w.resource::<Rows>();
        assert_eq!((r.sprint, r.run_ap, r.fov, r.autosave), (false, true, true, true), "the player's own back");
        assert!(w.resource::<crate::settings::KeptRows>().0.is_empty());
        assert!(status("tweak-run-ap-cost").is_none() && console_allowed());
        assert_eq!(rows_from(&[("tweak-run-ap-cost".into(), "1".into())]).map(|r| r.len()), Ok(1));
        assert!(rows_from(&[("field-of-view".into(), "1".into())]).is_err());
        assert!(rows_from(&[("autosave-travel".into(), "1".into())]).is_err());
    }
}
