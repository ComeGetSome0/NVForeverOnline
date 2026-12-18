//! NVForever online server's Discord bot (private fork, docs/design/online-server.md §26.168).
//!
//! It reads the game server's public status (`GET /status` on its HTTP port, 47961 by
//! default) every `every` seconds and keeps **one message** in a Discord channel up to date:
//! who is online, how many of the cap, the game's clock, the uptime; red when the server
//! does not answer twice running. If asked it also renames a **counter channel** (a voice
//! channel no one joins: "🟢 Online: 3/40"), at most once in [`RENAME_EVERY`], as
//! Discord allows two renames in ten minutes.
//!
//! It talks to Discord over its REST API only (no gateway connection), in one of two ways:
//! - **a bot**: `token` (or `NVF_DISCORD_TOKEN`) and `channel`, the bot invited to the
//!   server with "View Channel", "Send Messages", "Embed Links" (and "Manage Channels" for
//!   the counter);
//! - **a webhook**: `webhook` (or `NVF_DISCORD_WEBHOOK`), the channel's webhook URL; no
//!   counter then.
//!
//! The message's id is kept in `discord-message.txt` beside the settings, so a restart
//! edits the same message; a message deleted by hand is posted again.
//!
//! Settings: `nvf-discord [--config <file>] [--once] [--print]`; the file is
//! `server\discord.toml` beside the program (or `discord.toml`), the template is
//! tools/online/server/discord.toml. `--print` prints the message for the status now and
//! sends nothing; `--once` updates once and ends.

mod view;

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use view::{Lang, Look, Status};

/// Discord's REST API.
const API: &str = "https://discord.com/api/v10";
/// The least time between two renames of the counter channel (module notes).
const RENAME_EVERY: Duration = Duration::from_secs(5 * 60 + 10);
/// The fewest seconds between two updates.
const LEAST_EVERY: u64 = 15;
/// Status fetches failed in a row before the message turns red.
const DOWN_AFTER: u32 = 2;

/// The settings file (module notes).
#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
struct Settings {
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
    Bot { token: String, channel: String, counter: Option<String> },
    /// The webhook's `<id>/<token>`.
    Webhook(String),
}

/// The target the settings (and the environment's `token`/`webhook`) name.
fn target(s: &Settings, env_token: Option<String>, env_webhook: Option<String>) -> Result<Target, String> {
    let token = env_token.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| s.token.clone());
    let webhook = env_webhook.filter(|t| !t.trim().is_empty()).unwrap_or_else(|| s.webhook.clone());
    let token = token.trim().trim_start_matches("Bot ").to_string();
    if !token.is_empty() {
        if !is_id(&s.channel) {
            return Err("`channel` must be the channel's id (Discord: Developer Mode on, right click the channel, Copy Channel ID)".into());
        }
        let counter = Some(s.counter_channel.trim().to_string()).filter(|c| !c.is_empty());
        if counter.as_deref().is_some_and(|c| !is_id(c)) {
            return Err("`counter-channel` must be a channel's id".into());
        }
        return Ok(Target::Bot { token, channel: s.channel.trim().into(), counter });
    }
    let w = webhook.trim();
    if w.is_empty() {
        return Err("neither `token` + `channel` (a bot) nor `webhook` is set".into());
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
    target: Target,
    /// The file keeping the message's id.
    id_file: PathBuf,
    message: Option<String>,
    counter_name: Option<String>,
    renamed_at: Option<Instant>,
}

impl Bot {
    /// Post the message, or edit the one posted before (posting it again when it is gone).
    fn show(&mut self, payload: &serde_json::Value) -> Result<(), String> {
        let (base, token) = match &self.target {
            Target::Bot { token, channel, .. } => (format!("{API}/channels/{channel}/messages"), Some(token.clone())),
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
        let post = match &self.target {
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
        let Target::Bot { token, counter: Some(channel), .. } = &self.target else { return Ok(()) };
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
    let s: Settings = toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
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
        println!("counter: {}", view::counter_name(status.as_ref(), lang));
        return Ok(());
    }
    let target = target(&s, std::env::var("NVF_DISCORD_TOKEN").ok(), std::env::var("NVF_DISCORD_WEBHOOK").ok())?;
    let id_file = path.with_file_name("discord-message.txt");
    let message = std::fs::read_to_string(&id_file).ok().map(|t| t.trim().to_string()).filter(|t| is_id(t));
    let mut bot = Bot { agent, target, id_file, message, counter_name: None, renamed_at: None };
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
        let mut s = Settings { channel: "123456789012345678".into(), token: "Bot abc.def".into(), ..Settings::default() };
        assert_eq!(target(&s, None, None), Ok(Target::Bot { token: "abc.def".into(), channel: "123456789012345678".into(), counter: None }));
        // The environment's token wins over the file's.
        assert!(matches!(target(&s, Some("env".into()), None), Ok(Target::Bot { token, .. }) if token == "env"));
        s.counter_channel = "x".into();
        assert!(target(&s, None, None).is_err());
        s.channel = "general".into();
        assert!(target(&s, None, None).unwrap_err().contains("channel"));
        let s = Settings { webhook: "https://discord.com/api/webhooks/42/tok-EN_x?wait=true".into(), ..Settings::default() };
        assert_eq!(target(&s, None, None), Ok(Target::Webhook("42/tok-EN_x".into())));
        let s = Settings { webhook: "https://evil.example/api/webhooks/42/t".into(), ..Settings::default() };
        assert!(target(&s, None, None).is_err());
        assert!(target(&Settings::default(), None, None).unwrap_err().contains("neither"));
    }

    #[test]
    fn the_template_reads() {
        let text = include_str!("../../../tools/online/server/discord.toml");
        let s: Settings = toml::from_str(text).unwrap();
        assert_eq!(s.status_url, "http://127.0.0.1:47961/status");
        assert!(s.token.is_empty() && s.webhook.is_empty());
    }
}
