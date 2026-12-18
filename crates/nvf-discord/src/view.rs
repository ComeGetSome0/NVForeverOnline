//! What the bot shows (docs/design/online-server.md §26.168): the message's embed and the
//! counter channel's name, from the game server's public status. No I/O here.

use serde::Deserialize;
use serde_json::{json, Value};

/// The game server's `GET /status` (engine/nvforever/src/online/server/admin.rs
/// `public_status`); a field it lacks is left at its default.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Status {
    pub online: u32,
    pub max_players: u32,
    pub players: Vec<String>,
    pub uptime: Option<f64>,
    pub hour: Option<f64>,
    pub days: Option<f64>,
}

/// The language of the bot's words (settings `lang`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Ru,
    Uk,
    En,
}

impl Lang {
    /// `ru`, `uk` (or `ua`), `en`; anything else is Russian.
    pub fn named(word: &str) -> Lang {
        match word.trim().to_ascii_lowercase().as_str() {
            "en" => Lang::En,
            "uk" | "ua" => Lang::Uk,
            _ => Lang::Ru,
        }
    }
}

/// The bot's own words, a language each.
struct Words {
    online: &'static str,
    offline: &'static str,
    offline_note: &'static str,
    players: &'static str,
    nobody: &'static str,
    more: &'static str,
    address: &'static str,
    game_time: &'static str,
    day: &'static str,
    uptime: &'static str,
    hours: &'static str,
    minutes: &'static str,
    updated: &'static str,
    counter_online: &'static str,
}

fn words(lang: Lang) -> Words {
    match lang {
        Lang::Ru => Words {
            online: "Онлайн",
            offline: "Сервер недоступен",
            offline_note: "Сервер не отвечает. Возможно, рестарт или обновление.",
            players: "Игроки",
            nobody: "Сейчас никого нет",
            more: "и ещё",
            address: "Адрес",
            game_time: "Время в игре",
            day: "день",
            uptime: "Работает",
            hours: "ч",
            minutes: "мин",
            updated: "Обновлено",
            counter_online: "Онлайн",
        },
        Lang::Uk => Words {
            online: "Онлайн",
            offline: "Сервер недоступний",
            offline_note: "Сервер не відповідає. Можливо, рестарт або оновлення.",
            players: "Гравці",
            nobody: "Зараз нікого немає",
            more: "і ще",
            address: "Адреса",
            game_time: "Час у грі",
            day: "день",
            uptime: "Працює",
            hours: "год",
            minutes: "хв",
            updated: "Оновлено",
            counter_online: "Онлайн",
        },
        Lang::En => Words {
            online: "Online",
            offline: "Server offline",
            offline_note: "The server does not answer. It may be restarting or updating.",
            players: "Players",
            nobody: "Nobody is playing right now",
            more: "and",
            address: "Address",
            game_time: "Game time",
            day: "day",
            uptime: "Uptime",
            hours: "h",
            minutes: "min",
            updated: "Updated",
            counter_online: "Online",
        },
    }
}

/// What the message shows besides the status (the settings file).
pub struct Look<'a> {
    pub title: &'a str,
    /// The game's address players type, shown when not empty.
    pub address: &'a str,
    pub lang: Lang,
}

/// Green when up, red when not (Discord's own colours of the two).
const GREEN: u32 = 0x3BA55C;
const RED: u32 = 0xED4245;
/// A field's value holds at most this many characters (Discord's limit is 1024).
const FIELD_MOST: usize = 1000;

/// A player's name as plain text in Discord's Markdown (its marks escaped; no mention can
/// come of it, as the message allows none).
pub fn plain(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(c, '\\' | '*' | '_' | '~' | '`' | '|' | '>' | '#' | '[' | ']' | '(' | ')' | '<' | ':') {
            out.push('\\');
        }
        if !c.is_control() {
            out.push(c);
        }
    }
    out
}

/// The names joined, cut to [`FIELD_MOST`] with "and N more".
fn name_list(names: &[String], w: &Words) -> String {
    if names.is_empty() {
        return format!("*{}*", w.nobody);
    }
    let mut out = String::new();
    for (i, n) in names.iter().enumerate() {
        let piece = plain(n);
        let rest = names.len() - i;
        let tail = format!(" … {} {rest}", w.more);
        if out.chars().count() + piece.chars().count() + 2 + tail.chars().count() > FIELD_MOST {
            out.push_str(&tail);
            return out;
        }
        if !out.is_empty() {
            out.push_str(", ");
        }
        out.push_str(&piece);
    }
    out
}

/// Seconds as "2 h 15 min" (minutes only under an hour).
pub fn uptime_text(secs: f64, lang: Lang) -> String {
    let w = words(lang);
    let mins = (secs.max(0.0) / 60.0).floor() as u64;
    let (h, m) = (mins / 60, mins % 60);
    if h == 0 {
        format!("{m} {}", w.minutes)
    } else {
        format!("{h} {} {m} {}", w.hours, w.minutes)
    }
}

/// The game's hour (14.5) and days passed as "14:30, day 12".
pub fn clock_text(hour: f64, days: Option<f64>, lang: Lang) -> String {
    let w = words(lang);
    let mins = ((hour.rem_euclid(24.0)) * 60.0).floor() as u32;
    let time = format!("{:02}:{:02}", mins / 60 % 24, mins % 60);
    match days {
        Some(d) => format!("{time}, {} {}", w.day, d.max(0.0).floor() as u64 + 1),
        None => time,
    }
}

/// The message to post or edit: one embed, mentions off. `status` is `None` when the
/// server does not answer; `now` is the Unix time it is updated at.
pub fn message(status: Option<&Status>, look: &Look<'_>, now: u64) -> Value {
    let w = words(look.lang);
    let mut fields = Vec::new();
    let (color, description) = match status {
        Some(s) => {
            let cap = if s.max_players > 0 { format!(" / {}", s.max_players) } else { String::new() };
            fields.push(json!({ "name": format!("{} ({}{cap})", w.players, s.online), "value": name_list(&s.players, &w) }));
            if !look.address.is_empty() {
                fields.push(json!({ "name": w.address, "value": format!("`{}`", look.address.replace('`', "")), "inline": true }));
            }
            if let Some(h) = s.hour {
                fields.push(json!({ "name": w.game_time, "value": clock_text(h, s.days, look.lang), "inline": true }));
            }
            if let Some(u) = s.uptime {
                fields.push(json!({ "name": w.uptime, "value": uptime_text(u, look.lang), "inline": true }));
            }
            (GREEN, format!("🟢 **{}: {}{cap}**\n{}: <t:{now}:R>", w.online, s.online, w.updated))
        }
        None => (RED, format!("🔴 **{}**\n{}\n{}: <t:{now}:R>", w.offline, w.offline_note, w.updated)),
    };
    json!({
        "content": "",
        "embeds": [{ "title": look.title, "color": color, "description": description, "fields": fields }],
        "allowed_mentions": { "parse": [] },
    })
}

/// The counter channel's name: "🟢 Online: 3/40", or "🔴 offline" (at most 100 characters).
pub fn counter_name(status: Option<&Status>, lang: Lang) -> String {
    let w = words(lang);
    let name = match status {
        Some(s) if s.max_players > 0 => format!("🟢 {}: {}/{}", w.counter_online, s.online, s.max_players),
        Some(s) => format!("🟢 {}: {}", w.counter_online, s.online),
        None => format!("🔴 {}", w.offline),
    };
    name.chars().take(100).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status() -> Status {
        serde_json::from_str(r#"{"online":2,"max_players":40,"players":["Bob","@every_one*"],"uptime":8130.0,"hour":14.5,"days":11.0}"#).unwrap()
    }

    #[test]
    fn a_status_is_shown_green_with_its_players() {
        let look = Look { title: "NVForever Online", address: "1.2.3.4:47960", lang: Lang::En };
        let m = message(Some(&status()), &look, 1_700_000_000);
        let e = &m["embeds"][0];
        assert_eq!(e["color"], GREEN);
        assert!(e["description"].as_str().unwrap().starts_with("🟢 **Online: 2 / 40**"));
        assert!(e["description"].as_str().unwrap().ends_with("<t:1700000000:R>"));
        assert_eq!(e["fields"][0]["name"], "Players (2 / 40)");
        assert_eq!(e["fields"][0]["value"], "Bob, @every\\_one\\*");
        assert_eq!(e["fields"][1]["value"], "`1.2.3.4:47960`");
        assert_eq!(e["fields"][2]["value"], "14:30, day 12");
        assert_eq!(e["fields"][3]["value"], "2 h 15 min");
        assert_eq!(m["allowed_mentions"]["parse"], json!([]));
    }

    #[test]
    fn no_answer_is_shown_red() {
        let look = Look { title: "T", address: "", lang: Lang::Ru };
        let m = message(None, &look, 5);
        assert_eq!(m["embeds"][0]["color"], RED);
        assert!(m["embeds"][0]["description"].as_str().unwrap().contains("Сервер недоступен"));
        assert_eq!(counter_name(None, Lang::Ru), "🔴 Сервер недоступен");
        assert_eq!(counter_name(Some(&status()), Lang::Ru), "🟢 Онлайн: 2/40");
    }

    #[test]
    fn a_long_list_is_cut_with_how_many_more() {
        let names: Vec<String> = (0..300).map(|i| format!("Player{i:03}")).collect();
        let text = name_list(&names, &words(Lang::En));
        assert!(text.chars().count() <= FIELD_MOST);
        assert!(text.starts_with("Player000, Player001"));
        assert!(text.ends_with(&format!(" … and {}", 300 - text.matches("Player").count())));
        assert_eq!(name_list(&[], &words(Lang::En)), "*Nobody is playing right now*");
    }

    #[test]
    fn time_and_uptime_read_as_people_say_them() {
        assert_eq!(uptime_text(59.0, Lang::Ru), "0 мин");
        assert_eq!(uptime_text(3600.0 * 26.0 + 61.0, Lang::Uk), "26 год 1 хв");
        assert_eq!(clock_text(0.99, None, Lang::En), "00:59");
        assert_eq!(clock_text(23.999, Some(0.0), Lang::Ru), "23:59, день 1");
        assert_eq!(Lang::named("UA"), Lang::Uk);
        assert_eq!(Lang::named("xx"), Lang::Ru);
    }
}
