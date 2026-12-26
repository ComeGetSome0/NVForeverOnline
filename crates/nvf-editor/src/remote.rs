//! The server reached by its address (docs/design/online-server.md §26.264): what it has is
//! taken into a copy beside the editor (`quests-editor/<address>`), where the author works
//! as in any folder, and what the author changed is published from there.
//!
//! The copy keeps the server's side as it was last seen ([`BASE`]): what differs from it is
//! the author's own work, and what the server has other than it is another author's.

use nvf_quests::folder::{put, Folder, Place};
use nvf_quests::wire::{self, Done, Put, Refused, There, VERSION};
use nvf_quests::{model::Words, plugin};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The server's side as it was last seen, in the copy's folder.
const BASE: &str = "from-server.toml";

/// Why the server did not do it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fail {
    /// Another author changed the same since: take the server's and send again.
    Changed,
    /// In the window's languages.
    Say(Words),
}

fn say(en: impl Into<String>, ru: impl Into<String>) -> Fail {
    Fail::Say(Words { en: en.into(), ru: ru.into() })
}

/// The copy of the server at `address`.
pub fn copy(home: &Path, address: &str) -> Result<Place, String> {
    let (host, port) = wire::address(address)?;
    let name: String = format!("{host}_{port}").chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') { c } else { '_' }).collect();
    let mut place = Place::copy_of(home, &name);
    let there = base(&place);
    heard(&mut place, &there);
    Ok(place)
}

/// The server's side as it was last seen; empty before the first time.
pub fn base(place: &Place) -> There {
    std::fs::read_to_string(place.package.join(BASE)).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
}

pub fn keep_base(place: &Place, there: &There) -> Result<(), String> {
    put(&place.package.join(BASE), toml::to_string(there).map_err(|e| e.to_string())?.as_bytes())
}

/// What `there` says of the server, for the checks.
pub fn heard(place: &mut Place, there: &There) {
    place.remote = Some(there.package.clone());
    place.plugins = (!there.order.is_empty()).then(|| {
        let mut l = there.order.clone();
        // With no list in its settings it loads what lies in its folder, the quests' too.
        if !there.named && !l.iter().any(|p| p.eq_ignore_ascii_case(plugin::NAME)) {
            l.push(plugin::NAME.into());
        }
        l
    });
}

/// The server's plugins as the game fetched them when it joined this server: in a home
/// folder beside the editor (`home-*/server-content/servers/<address>`).
pub fn fetched(home: &Path, address: &str) -> Option<PathBuf> {
    let (host, port) = wire::address(address).ok()?;
    let mut homes: Vec<PathBuf> = std::fs::read_dir(home).ok()?.flatten().map(|e| e.path()).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.to_ascii_lowercase().starts_with("home-"))).collect();
    homes.sort();
    // The folder's name is the address as the player typed it: with the port or without.
    let typed = format!("{host}_{port}");
    let all: Vec<(String, PathBuf)> = homes.iter().filter_map(|h| std::fs::read_dir(h.join("server-content").join("servers")).ok()).flat_map(|rd| rd.flatten().map(|e| e.path())).filter(|p| p.is_dir()).filter_map(|p| Some((p.file_name()?.to_str()?.to_ascii_lowercase(), p))).collect();
    // Another server of the same host has another port: its plugins are not this one's.
    let bare = wire::address(&host).is_ok_and(|(_, usual)| usual == port).then_some(host.as_str());
    let found = [Some(typed.as_str()), bare].into_iter().flatten().find_map(|n| all.iter().find(|(name, _)| name == n)).map(|(_, p)| p.clone());
    found
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(5))).timeout_global(Some(Duration::from_secs(40))).http_status_as_error(false).build().into()
}

/// A signed request: the answer's code and text, which the server signed too.
fn ask(address: &str, key: &str, path: &str, body: Option<&str>) -> Result<(u16, String), Fail> {
    let base = wire::http_base(address).map_err(|e| say(e.clone(), format!("Адрес сервера: {e}")))?;
    let away = |e: ureq::Error| say(format!("The server's file port ({base}) does not answer: {e}. Is the server on, and its TCP port open?"), format!("Сервер не отвечает ({base}): {e}. Он включён, и его TCP-порт открыт?"));
    let read = |r: ureq::http::Response<ureq::Body>| r.into_body().into_with_config().limit(4 * wire::MOST).read_to_string().map_err(away);
    let agent = agent();
    let r = agent.get(&format!("{base}{}", wire::NONCE)).call().map_err(away)?;
    if r.status().as_u16() != 200 {
        return Err(say("This server takes no quests from the editor: its build is an older one, or it has no quests package", "Этот сервер не принимает квесты из редактора: у него старая сборка или нет пакета квестов"));
    }
    let nonce = read(r)?;
    let nonce = nonce.trim();
    // It goes into a header: a server's own is letters, digits and dashes.
    if nonce.len() > 200 || !nonce.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(say("The answer is not of an NVForever Online server", "Ответил не сервер NVForever Online"));
    }
    let method = if body.is_some() { "POST" } else { "GET" };
    let sign = wire::sign_request(key, nonce, method, path, body.unwrap_or_default().as_bytes());
    let url = format!("{base}{path}");
    let (id, headers) = (wire::key_id(key), [wire::KEY_HEADER, wire::NONCE_HEADER, wire::SIGN_HEADER]);
    let r = match body {
        Some(b) => agent.post(&url).header(headers[0], &id).header(headers[1], nonce).header(headers[2], &sign).send(b),
        None => agent.get(&url).header(headers[0], &id).header(headers[1], nonce).header(headers[2], &sign).call(),
    }
    .map_err(away)?;
    let code = r.status().as_u16();
    let signed = r.headers().get(wire::SIGN_HEADER).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let text = read(r)?;
    match code {
        403 => return Err(say("The server refused your key: ask its owner whether it is still good", "Сервер не принял твой ключ: спроси у владельца сервера, действует ли он")),
        404 => return Err(say("This server takes no quests yet: its owner gives you a key with `quests add <name>` in the server's console", "Этот сервер пока не принимает квесты: владелец даёт ключ командой `quests add <имя>` в консоли сервера")),
        _ => {}
    }
    if !wire::equal(&signed, &wire::sign_answer(key, nonce, code, text.as_bytes())) {
        return Err(say(format!("An answer ({code}) that is not the server's own: something on the way changed it"), format!("Ответ ({code}) подписан не сервером: его изменили по дороге")));
    }
    Ok((code, text))
}

fn read<T: serde::de::DeserializeOwned>(text: &str) -> Result<T, Fail> {
    toml::from_str(text).map_err(|e| say(format!("The server's answer cannot be read: {e}"), format!("Ответ сервера не читается: {e}")))
}

/// Everything the server has.
pub fn take(address: &str, key: &str) -> Result<There, Fail> {
    let (code, text) = ask(address, key, wire::ALL, None)?;
    if code != 200 {
        return Err(say(format!("The server answered {code}: {}", text.trim()), format!("Сервер ответил {code}: {}", text.trim())));
    }
    let there: There = read(&text)?;
    if there.version != VERSION {
        return Err(say("The editor and the server are of different builds: update the older one", "Редактор и сервер из разных сборок: обнови тот, что старше"));
    }
    Ok(there)
}

/// Send what the author changed.
pub fn publish(address: &str, key: &str, what: &Put) -> Result<Done, Fail> {
    let body = toml::to_string(what).map_err(|e| say(e.to_string(), e.to_string()))?;
    let (code, text) = ask(address, key, wire::PUT, Some(&body))?;
    match code {
        200 => read(&text),
        409 => Err(Fail::Changed),
        422 => {
            let r: Refused = read(&text)?;
            let list = |l: nvf_quests::model::Lang| r.why.iter().map(|w| w.shown(l).to_string()).collect::<Vec<_>>().join("\n");
            Err(say(format!("The server did not take them:\n{}", list(nvf_quests::model::Lang::En)), format!("Сервер не принял квесты:\n{}", list(nvf_quests::model::Lang::Ru))))
        }
        _ => Err(say(format!("The server answered {code}: {}", text.trim()), format!("Сервер ответил {code}: {}", text.trim()))),
    }
}

/// The folder of the copy, with what the server said of itself.
pub fn open(mut place: Place, there: &There) -> Folder {
    heard(&mut place, there);
    Folder::read(place)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plugins_are_those_of_this_server() {
        let home = std::env::temp_dir().join(format!("nvf-editor-fetched-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let of = |at: &str| home.join("home-player/server-content/servers").join(at);
        for at in ["10.0.0.1_47986", "10.0.0.1_47988", "example.org"] {
            std::fs::create_dir_all(of(at)).unwrap();
        }
        assert_eq!(fetched(&home, "10.0.0.1:47988"), Some(of("10.0.0.1_47988")));
        assert_eq!(fetched(&home, "Example.org"), Some(of("example.org")));
        assert_eq!(fetched(&home, "10.0.0.1:47990"), None);
        assert_eq!(fetched(&home, "example.org:47990"), None);
        let _ = std::fs::remove_dir_all(&home);
    }
}
