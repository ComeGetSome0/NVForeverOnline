//! NVForever online server's Discord bot (private fork, docs/design/online-server.md §26.168).
//!
//! It reads the game server's public status (`GET /status` on its HTTP port, 47961 by
//! default) every `every` seconds and shows it, by `mode`:
//! - **`status`** (the default, §26.171): the bot's own status line in the member list,
//!   "🟢 Онлайн: 3/40" (a green dot), "🔴 Сервер недоступен" (red) when the server does not
//!   answer twice running; through Discord's gateway ([`gateway`]). Only `token` is needed,
//!   the bot invited to the Discord server with no permissions at all.
//! - **`message`**: **one message** in a channel kept up to date: who is online, how many
//!   of the cap, the game's clock, the uptime; red when the server does not answer.
//! - **`both`**.
//!
//! If asked it also renames a **counter channel** (a voice channel no one joins:
//! "🟢 Online: 3/40"), at most once in [`RENAME_EVERY`], as Discord allows two renames in
//! ten minutes.
//!
//! The message goes over Discord's REST API in one of two ways:
//! - **a bot**: `token` (or `NVF_DISCORD_TOKEN`) and `channel`, the bot invited to the
//!   server with "View Channel", "Send Messages", "Embed Links" (and "Manage Channels" for
//!   the counter);
//! - **a webhook**: `webhook` (or `NVF_DISCORD_WEBHOOK`), the channel's webhook URL; no
//!   status line and no counter then.
//!
//! The message's id is kept in `discord-message.txt` beside the settings, so a restart
//! edits the same message; a message deleted by hand is posted again.
//!
//! Settings: `nvf-discord [--config <file>] [--once] [--print]`; the file is
//! `server\discord.toml` beside the program (or `discord.toml`), the template is
//! tools/online/server/discord.toml. `--print` prints the message for the status now and
//! sends nothing; `--once` updates once and ends (keeping the status line 30 s).

mod gateway;
mod view;

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use view::{Lang, Look, Status};

/// Discord's REST API.
const API: &str = "https://discord.com/api/v10";
/// The least time between two renames of the counter channel (module notes).
const RENAME_EVERY: Duration = Duration::from_secs(5 * 60 + 10);
/// The fewest seconds between two updates.
const LEAST_EVERY: u64 = 15;
/// How long `--once` keeps the status line before it ends.
const ONCE_SHOWN: Duration = Duration::from_secs(30);
/// Status fetches failed in a row before the message turns red.
const DOWN_AFTER: u32 = 2;

/// The settings file (module notes).
#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
struct Settings {
    mode: String,
    activity: String,
    status_url: String,
    every: u64,
    title: String,
    address: String,
    lang: String,
    token: String,
    channel: String,
    counter_channel: String,
    webhook: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: "status".into(),
            activity: "custom".into(),
            status_url: "http://127.0.0.1:47961/status".into(),
            every: 60,
            title: "NVForever Online".into(),
            address: String::new(),
            lang: "ru".into(),
            token: String::new(),
            channel: String::new(),
            counter_channel: String::new(),
            webhook: String::new(),
        }
    }
}

/// Where the message goes.
#[derive(Debug, PartialEq)]
enum Target {
    Bot { token: String, channel: String },
    /// The webhook's `<id>/<token>`.
    Webhook(String),
}

/// What the bot does (module notes), from the settings and the environment.
#[derive(Debug, PartialEq)]
struct Plan {
    /// The bot's token, for the status line and the counter.
    token: Option<String>,
    /// The status line (`mode` status or both).
    presence: Option<gateway::Activity>,
    /// The message (`mode` message or both).
    message: Option<Target>,
    /// The counter channel's id.
    counter: Option<String>,
}

/// The plan the settings (and the environment's `token`/`webhook`) name.
fn plan(s: &Settings, env_token: Option<String>, env_webhook: Option<String>) -> Result<Plan, String> {
    let token = env_token.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| s.token.clone());
    let webhook = env_webhook.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| s.webhook.clone());
    let token = Some(token.trim().trim_start_matches("Bot ").to_string()).filter(|t| !t.is_empty());
    let (status, message) = match s.mode.trim().to_ascii_lowercase().as_str() {
        "" | "status" => (true, false),
        "message" => (false, true),
        "both" => (true, true),
        other => return Err(format!("`mode` is status, message or both, not {other:?}")),
    };
    let counter = Some(s.counter_channel.trim().to_string()).filter(|c| !c.is_empty());
    if counter.as_deref().is_some_and(|c| !is_id(c)) {
        return Err("`counter-channel` must be a channel's id".into());
    }
    if counter.is_some() && token.is_none() {
        return Err("`counter-channel` needs the bot's `token`".into());
    }
    let presence = if status {
        if token.is_none() {
            return Err("the bot's status line needs its `token` (or NVF_DISCORD_TOKEN); a webhook cannot have one (mode = \"message\")".into());
        }
        Some(gateway::Activity::named(&s.activity)?)
    } else {
        None
    };
    let message = if message { Some(target(&token, &s.channel, &webhook)?) } else { None };
    Ok(Plan { token, presence, message, counter })
}

/// Where the message goes: the bot's channel, else the webhook.
fn target(token: &Option<String>, channel: &str, webhook: &str) -> Result<Target, String> {
    if let Some(token) = token {
        if !is_id(channel) {
            return Err("`channel` must be the channel's id (Discord: Developer Mode on, right click the channel, Copy Channel ID)".into());
        }
        return Ok(Target::Bot { token: token.clone(), channel: channel.trim().into() });
    }
    let w = webhook.trim();
    if w.is_empty() {
        return Err("the message needs `token` + `channel` (a bot) or `webhook`".into());
    }
    let rest = ["https://discord.com/api/webhooks/", "https://discordapp.com/api/webhooks/", "https://ptb.discord.com/api/webhooks/", "https://canary.discord.com/api/webhooks/"]
        .iter()
        .find_map(|p| w.strip_prefix(p))
        .ok_or("`webhook` must be a Discord webhook URL (https://discord.com/api/webhooks/<id>/<token>)")?;
    let rest = rest.split('?').next().unwrap_or("").trim_end_matches('/');
    match rest.split_once('/') {
        Some((id, tok)) if is_id(id) && !tok.is_empty() && !tok.contains('/') => Ok(Target::Webhook(rest.into())),
        _ => Err("`webhook` must be a Discord webhook URL (https://discord.com/api/webhooks/<id>/<token>)".into()),
    }
}

/// The status URL as ureq takes it: `http://` put in front of an address written without it
/// (`127.0.0.1:47961/status`), `/status` after one with no path (§26.173); a scheme other
/// than http(s) is an error.
fn status_url(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(Settings::default().status_url);
    }
    let lower = raw.to_ascii_lowercase();
    let url = if lower.starts_with("http://") || lower.starts_with("https://") {
        raw.to_string()
    } else if raw.contains("://") {
        return Err(format!("`status-url` {raw:?}: only http:// or https:// (e.g. http://127.0.0.1:47961/status)"));
    } else {
        format!("http://{raw}")
    };
    let after = url.find("://").map_or(0, |i| i + 3);
    let host = &url[after..];
    if host.is_empty() || host.starts_with('/') {
        return Err(format!("`status-url` {raw:?} names no address (e.g. http://127.0.0.1:47961/status)"));
    }
    Ok(if host.contains('/') { url } else { format!("{url}/status") })
}

/// A word for an operator whose `status-url` names the game's own port (UDP), not its HTTP one.
fn port_hint(url: &str) -> Option<String> {
    let after = url.find("://").map_or(0, |i| i + 3);
    let host = url[after..].split('/').next().unwrap_or("");
    let port: u16 = host.rsplit_once(':')?.1.parse().ok()?;
    (port == 47960).then(|| format!("`status-url` names port {port}, the game's own (UDP); the status is on its HTTP port, the game's + 1 (47961 by default)"))
}

fn is_id(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit())
}

/// The settings file: `--config`, else `server\discord.toml` or `discord.toml` beside the
/// program, else in the folder it runs in.
fn settings_path(given: Option<PathBuf>) -> Result<PathBuf, String> {
    if let Some(p) = given {
        return Ok(p);
    }
    let mut dirs = Vec::new();
    if let Some(d) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        dirs.push(d);
    }
    if let Ok(d) = std::env::current_dir() {
        dirs.push(d);
    }
    for d in &dirs {
        for p in [d.join("server").join("discord.toml"), d.join("discord.toml")] {
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    Err("no settings: put server\\discord.toml beside nvf-discord.exe (template: tools/online/server/discord.toml) or pass --config <file>".into())
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The agent for both the game server (plain http) and Discord (https): 15 s a request,
/// a status other than 2xx is an answer, not an error.
fn agent() -> ureq::Agent {
    let tls = ureq::tls::TlsConfig::builder().provider(ureq::tls::TlsProvider::NativeTls).root_certs(ureq::tls::RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(Duration::from_secs(15)))
        .http_status_as_error(false)
        .user_agent(concat!("DiscordBot (https://github.com/ComeGetSome0/NVForeverOnline, ", env!("CARGO_PKG_VERSION"), ")"))
        .build()
        .into()
}

fn fetch_status(agent: &ureq::Agent, url: &str) -> Result<Status, String> {
    let mut r = agent.get(url).call().map_err(|e| format!("{url}: {e}"))?;
    if r.status() != 200 {
        return Err(format!("{url}: HTTP {}", r.status()));
    }
    let text = r.body_mut().read_to_string().map_err(|e| format!("{url}: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("{url}: {e}"))
}

/// A Discord answer: its HTTP status and body.
struct Answer {
    code: u16,
    body: String,
}

/// One request to Discord; a 429 waits as long as Discord says and tries again (twice at most).
fn discord(agent: &ureq::Agent, method: &str, url: &str, token: Option<&str>, body: &serde_json::Value) -> Result<Answer, String> {
    for _ in 0..3 {
        let text = body.to_string();
        let mut req = match method {
            "POST" => agent.post(url),
            "PATCH" => agent.patch(url),
            _ => return Err(format!("{method}?")),
        }
        .header("Content-Type", "application/json");
        if let Some(t) = token {
            req = req.header("Authorization", &format!("Bot {t}"));
        }
        let mut r = req.send(text).map_err(|e| format!("Discord: {e}"))?;
        let code = r.status().as_u16();
        let body = r.body_mut().read_to_string().unwrap_or_default();
        if code == 429 {
            let wait = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|v| v["retry_after"].as_f64()).unwrap_or(5.0);
            eprintln!("nvf-discord: Discord asks to wait {wait:.1} s");
            std::thread::sleep(Duration::from_secs_f64(wait.clamp(0.5, 120.0)));
            continue;
        }
        return Ok(Answer { code, body });
    }
    Err("Discord: too many requests".into())
}

/// Why Discord refused, in words the operator can act on.
fn refused(what: &str, a: &Answer) -> String {
    let hint = match a.code {
        401 => " (the token is wrong: Discord Developer Portal → the app → Bot → Reset Token)",
        403 => " (the bot lacks a permission in that channel: View Channel, Send Messages, Embed Links; Manage Channels for the counter)",
        404 => " (no such channel or webhook)",
        _ => "",
    };
    format!("{what}: Discord answered {}{hint}: {}", a.code, a.body.chars().take(300).collect::<String>())
}

/// The bot's state between updates.
struct Bot {
    agent: ureq::Agent,
    target: Option<Target>,
    token: Option<String>,
    counter: Option<String>,
    /// The file keeping the message's id.
    id_file: PathBuf,
    message: Option<String>,
    counter_name: Option<String>,
    renamed_at: Option<Instant>,
}

impl Bot {
    /// Post the message, or edit the one posted before (posting it again when it is gone).
    fn show(&mut self, payload: &serde_json::Value) -> Result<(), String> {
        let Some(target) = &self.target else { return Ok(()) };
        let (base, token) = match target {
            Target::Bot { token, channel } => (format!("{API}/channels/{channel}/messages"), Some(token.clone())),
            Target::Webhook(hook) => (format!("{API}/webhooks/{hook}/messages"), None),
        };
        if let Some(id) = self.message.clone() {
            let a = discord(&self.agent, "PATCH", &format!("{base}/{id}"), token.as_deref(), payload)?;
            if (200..300).contains(&a.code) {
                return Ok(());
            }
            if a.code != 404 {
                return Err(refused("editing the message", &a));
            }
            eprintln!("nvf-discord: the message {id} is gone; posting a new one");
            self.message = None;
        }
        let post = match target {
            Target::Bot { .. } => base,
            Target::Webhook(hook) => format!("{API}/webhooks/{hook}?wait=true"),
        };
        let a = discord(&self.agent, "POST", &post, token.as_deref(), payload)?;
        if !(200..300).contains(&a.code) {
            return Err(refused("posting the message", &a));
        }
        let id = serde_json::from_str::<serde_json::Value>(&a.body).ok().and_then(|v| v["id"].as_str().map(String::from)).ok_or("Discord: the posted message has no id")?;
        if let Err(e) = std::fs::write(&self.id_file, format!("{id}\n")) {
            eprintln!("nvf-discord: {}: {e} (a restart posts a new message)", self.id_file.display());
        }
        println!("nvf-discord: posted the status message {id}");
        self.message = Some(id);
        Ok(())
    }

    /// Rename the counter channel when its name changed and Discord allows it now.
    fn count(&mut self, name: String) -> Result<(), String> {
        let (Some(token), Some(channel)) = (&self.token, &self.counter) else { return Ok(()) };
        if self.counter_name.as_deref() == Some(name.as_str()) || self.renamed_at.is_some_and(|t| t.elapsed() < RENAME_EVERY) {
            return Ok(());
        }
        let a = discord(&self.agent, "PATCH", &format!("{API}/channels/{channel}"), Some(token), &serde_json::json!({ "name": name }))?;
        self.renamed_at = Some(Instant::now());
        if !(200..300).contains(&a.code) {
            return Err(refused("renaming the counter channel", &a));
        }
        self.counter_name = Some(name);
        Ok(())
    }
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let (mut config, mut once, mut print) = (None, false, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" => config = Some(PathBuf::from(args.next().ok_or("--config needs a file")?)),
            "--once" => once = true,
            "--print" => print = true,
            "-h" | "--help" => {
                println!("nvf-discord [--config <file>] [--once] [--print]\nKeeps a Discord message showing who is online on an NVForever server (settings: server\\discord.toml).");
                return Ok(());
            }
            other => return Err(format!("unknown argument {other} (--help)")),
        }
    }
    let path = settings_path(config)?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut s: Settings = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    s.status_url = status_url(&s.status_url).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(hint) = port_hint(&s.status_url) {
        eprintln!("nvf-discord: {hint}");
    }
    let lang = Lang::named(&s.lang);
    let look = Look { title: &s.title, address: &s.address, lang };
    let agent = agent();
    if print {
        let status = fetch_status(&agent, &s.status_url);
        if let Err(e) = &status {
            eprintln!("nvf-discord: {e}");
        }
        let status = status.ok();
        println!("{}", serde_json::to_string_pretty(&view::message(status.as_ref(), &look, now_unix())).unwrap_or_default());
        println!("status line / counter: {}", view::counter_name(status.as_ref(), lang));
        return Ok(());
    }
    let plan = plan(&s, std::env::var("NVF_DISCORD_TOKEN").ok(), std::env::var("NVF_DISCORD_WEBHOOK").ok())?;
    // The status line: the gateway's thread shows what this holds.
    let wanted = Arc::new(Mutex::new(gateway::Presence { text: view::counter_name(None, lang), up: false }));
    if let (Some(activity), Some(token)) = (plan.presence, &plan.token) {
        gateway::start(token.clone(), activity, wanted.clone());
    }
    let id_file = path.with_file_name("discord-message.txt");
    let message = std::fs::read_to_string(&id_file).ok().map(|t| t.trim().to_string()).filter(|t| is_id(t));
    let mut bot = Bot { agent, target: plan.message, token: plan.token, counter: plan.counter, id_file, message, counter_name: None, renamed_at: None };
    let every = Duration::from_secs(s.every.max(LEAST_EVERY));
    println!("nvf-discord: {} every {} s from {}", path.display(), every.as_secs(), s.status_url);
    let mut failed = 0u32;
    let mut last: Option<Status> = None;
    loop {
        let started = Instant::now();
        match fetch_status(&bot.agent, &s.status_url) {
            Ok(st) => {
                failed = 0;
                last = Some(st);
            }
            Err(e) => {
                failed += 1;
                eprintln!("nvf-discord: {e}");
                if failed >= DOWN_AFTER {
                    last = None;
                }
            }
        }
        if let Ok(mut p) = wanted.lock() {
            *p = gateway::Presence { text: view::counter_name(last.as_ref(), lang), up: last.is_some() };
        }
        if let Err(e) = bot.show(&view::message(last.as_ref(), &look, now_unix())) {
            eprintln!("nvf-discord: {e}");
            if once {
                return Err(e);
            }
        }
        if let Err(e) = bot.count(view::counter_name(last.as_ref(), lang)) {
            eprintln!("nvf-discord: {e}");
        }
        if once {
            // The status line lasts while the bot is logged in: shown for a while, then gone.
            if plan.presence.is_some() {
                std::thread::sleep(ONCE_SHOWN);
            }
            return Ok(());
        }
        std::thread::sleep(every.saturating_sub(started.elapsed()));
    }
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("nvf-discord: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bot_or_a_webhook_is_named() {
        use gateway::Activity;
        // The default: the status line only, a token is all it needs.
        let mut s = Settings { token: "Bot abc.def".into(), ..Settings::default() };
        assert_eq!(plan(&s, None, None), Ok(Plan { token: Some("abc.def".into()), presence: Some(Activity::Custom), message: None, counter: None }));
        // The environment's token wins over the file's.
        assert_eq!(plan(&s, Some("env".into()), None).unwrap().token.as_deref(), Some("env"));
        assert!(plan(&Settings::default(), None, None).unwrap_err().contains("token"));
        s.activity = "playing".into();
        assert_eq!(plan(&s, None, None).unwrap().presence, Some(Activity::Playing));
        // The message too: a channel's id.
        s.mode = "both".into();
        assert!(plan(&s, None, None).unwrap_err().contains("channel"));
        s.channel = "123456789012345678".into();
        assert_eq!(plan(&s, None, None).unwrap().message, Some(Target::Bot { token: "abc.def".into(), channel: "123456789012345678".into() }));
        s.counter_channel = "x".into();
        assert!(plan(&s, None, None).is_err());
        s.counter_channel = "42".into();
        assert_eq!(plan(&s, None, None).unwrap().counter.as_deref(), Some("42"));
        s.mode = "loud".into();
        assert!(plan(&s, None, None).unwrap_err().contains("mode"));
        // A webhook: the message only.
        let s = Settings { mode: "message".into(), webhook: "https://discord.com/api/webhooks/42/tok-EN_x?wait=true".into(), ..Settings::default() };
        assert_eq!(plan(&s, None, None).unwrap(), Plan { token: None, presence: None, message: Some(Target::Webhook("42/tok-EN_x".into())), counter: None });
        let s = Settings { mode: "status".into(), webhook: "https://discord.com/api/webhooks/42/t".into(), ..Settings::default() };
        assert!(plan(&s, None, None).unwrap_err().contains("webhook"));
        let s = Settings { mode: "message".into(), webhook: "https://evil.example/api/webhooks/42/t".into(), ..Settings::default() };
        assert!(plan(&s, None, None).is_err());
        let s = Settings { mode: "message".into(), ..Settings::default() };
        assert!(plan(&s, None, None).unwrap_err().contains("webhook"));
    }

    #[test]
    fn a_status_url_without_http_is_taken() {
        assert_eq!(status_url("127.0.0.1:47961/status").unwrap(), "http://127.0.0.1:47961/status");
        assert_eq!(status_url(" 62.83.55.20:47961 ").unwrap(), "http://62.83.55.20:47961/status");
        assert_eq!(status_url("http://h:1/x").unwrap(), "http://h:1/x");
        assert_eq!(status_url("HTTPS://h").unwrap(), "HTTPS://h/status");
        assert_eq!(status_url("").unwrap(), "http://127.0.0.1:47961/status");
        assert!(status_url("ftp://h/status").is_err() && status_url("http://").is_err() && status_url("/status").is_err());
        assert!(port_hint("http://62.83.55.20:47960/status").unwrap().contains("47961"));
        assert!(port_hint("http://127.0.0.1:47961/status").is_none() && port_hint("http://h/status").is_none());
    }

    #[test]
    fn the_template_reads() {
        let text = include_str!("../../../tools/online/server/discord.toml");
        let s: Settings = toml::from_str(text).unwrap();
        assert_eq!(s.status_url, "http://127.0.0.1:47961/status");
        assert!(s.token.is_empty() && s.webhook.is_empty());
        assert_eq!((s.mode.as_str(), s.activity.as_str()), ("status", "custom"));
    }
}
