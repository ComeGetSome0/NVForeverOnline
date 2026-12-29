//! The server's side of [`crate::online::terminals`]: what only an online server runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::terminals::*;
use crate::online::lang;
use crate::online::server::bank::{self, Ask, Done, Kind, Refused};
use crate::online::server::housing::{By, HomeAsk, Round};
use crate::online::server::ops::{Holder, Holdings, Key, Live};
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_game::online::bank::{offered, CAPS};
use fnv_sim::FormId;
use nvf_net::repl::{self, Term, TermPage};
use nvf_net::sessions::SessionId;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// A command sooner than this after the player's last is not taken (the page again)
/// [design: a person does not choose ten rows a second].
pub(in crate::online) const GAP: Duration = Duration::from_millis(120);

/// Recipients a transfer's page lists at most [design: a terminal's screen of rows].
pub(super) const RECIPIENTS: usize = 10;

/// Why a player cannot use banker `b` now (its text's key, `server::lang`), if it cannot
/// (module notes): the player's and the banker's spots, whether the banker stands in the
/// world, is dead, fights.
pub(in crate::online) fn banker_refusal(player: Option<super::server::checks::Spot>, banker: Option<super::server::checks::Spot>, stands: bool, dead: bool, fighting: bool) -> Option<&'static str> {
    if !stands {
        return Some("bank.banker-gone");
    }
    if dead {
        return Some("bank.banker-dead");
    }
    if fighting {
        return Some("bank.banker-busy");
    }
    super::server::checks::within(player, banker, fnv_game::remote_talk::REACH as f32).err().map(|_| "bank.banker-far")
}

/// A reference a setting names: a FormID in hex (`0x` or eight digits) or an Editor ID.
pub(in crate::online) fn reference_named(game: &fnv_game::Game<'_>, name: &str) -> Option<u32> {
    let hex = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")).or((name.len() == 8).then_some(name));
    if let Some(id) = hex.and_then(|h| u32::from_str_radix(h, 16).ok()) {
        return Some(id);
    }
    game.data.by_edid(name).map(|f| f.0)
}

/// Whether reference `r` stands in the world (there, not deleted, enabled).
pub(super) fn stands(world: &fnv_sim::World<'_>, r: u32) -> bool {
    match world.peek(FormId(r)) {
        Some(s) => !s.deleted() && s.enabled(),
        None => world.placed.get(FormId(r)).is_some(),
    }
}

/// Why `actor` cannot use terminal `r` now, if it cannot (module notes): its text's key
/// (`server::lang`).
pub(super) fn out_of_reach(world: &fnv_sim::World<'_>, actor: FormId, r: u32) -> Option<&'static str> {
    use super::server::checks::spot_of;
    if !stands(world, r) {
        return Some("bank.not-working");
    }
    let (Some((sa, pa)), Some((st, pt))) = (spot_of(world, actor), spot_of(world, FormId(r))) else { return Some("bank.too-far") };
    let d2: f64 = (0..3).map(|i| f64::from(pa[i] - pt[i]).powi(2)).sum();
    (sa != st || d2 > fnv_game::remote_talk::REACH.powi(2)).then_some("bank.too-far")
}

/// The page that closes the player's screen (page 0).
pub(super) fn closing(reference: u32) -> TermPage {
    TermPage { reference, page: 0, ..Default::default() }
}

/// What a command asks.
pub(super) enum Asked {
    Open,
    Row(u16),
    Amount(u32),
}

/// The session of the player whose character has `account`, when on the server.
pub(super) fn session_of(chars: &crate::online::ServerCharacters, sessions: &crate::online::Sessions, account: u32) -> Option<SessionId> {
    sessions.iter().filter(|e| e.closing.is_none()).map(|e| e.id).find(|s| chars.characters.public_of(*s) == Some(account))
}

/// The server, each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn terminals_server(
    mut online_state: ResMut<OnlineState>,
    mut chars: ResMut<crate::online::ServerCharacters>,
    mut persist: ResMut<crate::online::PersistenceQueue>,
    sessions: Res<crate::online::Sessions>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    script: Option<Res<nvf_play::script::ScriptState>>,
    mut progress: Option<ResMut<nvf_play::online::progress::OnlineProgress>>,
    mut factions: ResMut<super::factions::Factions>,
    mut housing: ResMut<super::housing::Housing>,
) {
    let online_state = &mut *online_state;
    let housing = &mut *housing;
    let factions = &mut *factions;
    let chars = &mut *chars;
    let persist = &mut *persist;
    let heard = std::mem::take(&mut online_state.repl.term_in);
    if online_state.link.as_ref().is_none_or(|l| !l.is_host()) {
        return;
    }
    let Some(sim) = sim.as_deref_mut() else { return };
    let rt = script.as_deref().and_then(|s| s.rt.as_ref());
    let settings = bank::settings();
    let t = &mut online_state.terminals;
    // The list, made again when the placed ones changed (and once the game is there).
    let banks = &chars.characters.banks;
    if let (true, Some(rt)) = (t.made != Some(banks.rev), rt) {
        let mut sources: BTreeMap<u32, &'static str> = BTreeMap::new();
        // A plugin's: every reference of a terminal whose Editor ID starts with
        // `NVFBankTerminal` (`bank::ESP_TERMINAL`), by Editor ID, never by FormID.
        let prefix = bank::ESP_TERMINAL.to_ascii_lowercase();
        let bases: std::collections::BTreeSet<FormId> = rt.game.data.edids.iter().filter(|(e, id)| e.starts_with(&prefix) && sim.forms.sig(**id) == Some(*b"TERM")).map(|(_, id)| *id).collect();
        if !bases.is_empty() {
            for (r, p) in &sim.world.placed.refs {
                if bases.contains(&p.base) {
                    sources.insert(r.0, "esp");
                }
            }
        }
        for name in &settings.terminals {
            match reference_named(&rt.game, name) {
                Some(r) => {
                    sources.entry(r).or_insert("config");
                }
                None => warn!("terminals: [bank] terminals names {name:?}, no reference of the load order"),
            }
        }
        for r in &banks.placed {
            sources.insert(*r, "placed");
        }
        let refs: Vec<u32> = sources.keys().copied().collect();
        let count = |what: &str| sources.values().filter(|s| **s == what).count();
        info!(
            "terminals: the bank's terminals: {} ({} of plugins' {} bases, {} placed, {} of [bank] terminals)",
            if refs.is_empty() { "none (bank place, [bank] terminals, or a plugin's NVFBankTerminal)".into() } else { refs.iter().map(|r| format!("{r:08X}")).collect::<Vec<_>>().join(", ") },
            count("esp"),
            bases.len(),
            count("placed"),
            count("config")
        );
        t.sources = sources;
        t.refs = refs;
        t.made = Some(banks.rev);
        let (bankers, cell_vaults) = make_bankers(&sim.world, rt, banks, &settings);
        info!(
            "terminals: the bankers: {} ({} of plugins, {} of [bank] bankers, {} by bank banker); vaults of their cells: {}",
            if bankers.is_empty() { "none (an NPC whose Editor ID starts with NVFBanker, [bank] bankers, bank banker)".into() } else { bankers.iter().map(|(r, b)| format!("{r:08X} at {} ({})", b.bank, b.shown)).collect::<Vec<_>>().join(", ") },
            bankers.values().filter(|b| b.source == "esp").count(),
            bankers.values().filter(|b| b.source == "config").count(),
            bankers.values().filter(|b| b.source == "placed").count(),
            if cell_vaults.is_empty() { "none".into() } else { cell_vaults.iter().map(|(r, b)| format!("{r:08X} {b}")).collect::<Vec<_>>().join(", ") },
        );
        t.bankers = bankers;
        chars.characters.banks.cell_vaults = cell_vaults;
        if let Some(p) = progress.as_deref_mut() {
            p.bankers = t.bankers.keys().copied().collect();
        }
    }
    // A talk with a banker: the bank's screen instead (`nvf_play::online::progress`).
    if let Some(p) = progress.as_deref_mut() {
        for (slot, banker) in std::mem::take(&mut p.banker_talks) {
            if let Some(e) = sessions.iter().find(|e| e.id.slot() == slot && e.closing.is_none()) {
                t.asks.push((e.id, Some(banker)));
            }
        }
    }
    let link = online_state.link.as_ref().expect("hosting");
    // The bankers are told with the terminals: a player's game offers a talk with one
    // though the actor has nothing to say to a guest (no service of its own, or its
    // quest not running on this server: `server-quests = 'own'`), and opens its screen
    // (`nvf_play::activate::server_talkers`; the owner's test of 2026-12-12).
    // The scripts' terminals too (`nvf.world.terminal`, §26.158): their uses go to the
    // scripts (`activate`).
    let script_terms = super::scripting::terminals();
    let mut screens: Vec<u32> = t.refs.iter().copied().chain(t.bankers.keys().copied()).collect();
    screens.extend(script_terms.keys().copied().filter(|r| !t.refs.contains(r) && !t.bankers.contains_key(r)));
    // The capture points' (`captures`, §26.293): their uses go to it.
    let capture_terms = super::captures::terminals();
    screens.extend(capture_terms.iter().copied().filter(|r| !screens.contains(r)).collect::<Vec<_>>());
    // With them the NPCs whose lines the server alone has (§26.276).
    let now_told = (screens, super::quests::talkers());
    for e in sessions.iter().filter(|e| e.closing.is_none() && e.account.is_some()) {
        let told = t.told.get(&e.id);
        if online_state.peers.of(e.id).is_none() || told == Some(&now_told) {
            continue;
        }
        if told.map(|t| &t.0) != Some(&now_told.0) {
            link.send_to(e.id, repl::pack_term(&Term::Remote { references: now_told.0.clone() }));
        }
        if told.map(|t| &t.1) != Some(&now_told.1) {
            link.send_to(e.id, repl::pack_term(&Term::Talkers { bases: now_told.1.clone() }));
        }
        t.told.insert(e.id, now_told.clone());
    }
    let langs = &online_state.langs;
    let lang_of = |s: SessionId| langs.get(&s).map_or(lang::ENGLISH, String::as_str).to_string();
    let actors = Live::actors_of(&online_state.peers, &sessions);
    let now = Instant::now();
    // The chat's `/pay <name> <caps>` (module notes).
    for (id, words) in std::mem::take(&mut t.pays) {
        let l = lang_of(id);
        let who = sessions.name(id).unwrap_or("?").to_string();
        let tell = |text: String| {
            link.send_to(id, repl::pack_notice(&text));
        };
        let (Some(actor), Some(account), true) = (online_state.peers.stand_in(id), chars.characters.public_of(id), sessions.live(id)) else { continue };
        let mut parts: Vec<&str> = words.split_whitespace().collect();
        let amount = parts.pop().and_then(|a| a.parse::<i64>().ok());
        let name = parts.join(" ");
        let (Some(amount), false) = (amount, name.is_empty()) else {
            // Its usage in the asker's chat, not a notice (§26.138).
            super::chat::help(link, id, &lang::text(&l, "bank.pay-usage", &[]));
            continue;
        };
        if !chars.characters.banks.loaded {
            tell(lang::text(&l, "bank.closed", &[]));
            continue;
        }
        if !settings.pay_anywhere && t.refs.iter().all(|r| out_of_reach(&sim.world, actor, *r).is_some()) {
            info!("terminals: {who}'s /pay {words}: no bank terminal within reach");
            tell(lang::text(&l, "bank.pay-terminal", &[]));
            continue;
        }
        if settings.rules.no_combat && crate::online::server::combat_lock::fighting(id) {
            tell(lang::text(&l, "bank.combat", &[]));
            continue;
        }
        // A player on the server by its name, else a kept character's.
        let low = name.to_lowercase();
        let on = online_state.peers.slots().filter(|(_, p)| p.name.to_lowercase() == low).find_map(|(slot, _)| sessions.iter().find(|e| e.id.slot() == slot && e.closing.is_none()).and_then(|e| chars.characters.public_of(e.id)));
        let Some(to) = on.or_else(|| chars.characters.banks.account_named(&name)) else {
            tell(lang::text(&l, "bank.refused-recipient", &[]));
            continue;
        };
        t.pay_serial = t.pay_serial.wrapping_add(1);
        let key = Key { session: id, kind: "pay", serial: t.pay_serial };
        let frozen = chars.characters.banks.frozen(account);
        let to_session = session_of(chars, &sessions, to).map(|s| (s, lang_of(s)));
        let to_name = chars.characters.banks.name_of(to);
        let reply = |d: &Done| Some(repl::pack_notice(&lang::text(&l, "bank.paid", &[("amount", &d.quote.amount), ("name", &to_name), ("fee", &d.quote.fee), ("balance", &d.balance)])));
        let ask = Send { id, who: &who, account, to, amount, key, frozen };
        if let Err(why) = transfer(ask, &settings, chars, persist, &mut sim.world, actors.clone(), to_session, reply) {
            info!("terminals: {who}'s /pay {words} refused: {}", match &why {
                Before::Refused(r) => r.to_string(),
                Before::Limit(left) => format!("over the daily limit ({left} left)"),
            });
            tell(why.text(&l));
        }
    }
    // A banker's screen asked (a talk, `/bank`): checked, then opened on the player's game.
    for (id, banker) in std::mem::take(&mut t.asks) {
        let l = lang_of(id);
        let who = sessions.name(id).unwrap_or("?").to_string();
        let tell = |text: String| {
            link.send_to(id, repl::pack_notice(&text));
        };
        let (Some(actor), true) = (online_state.peers.stand_in(id), sessions.live(id)) else { continue };
        let player = super::server::checks::spot_of(&sim.world, actor);
        // `/bank`: the nearest banker within reach.
        let banker = banker.or_else(|| {
            t.bankers.keys().copied().filter_map(|b| Some((b, super::server::checks::within(player, super::server::checks::spot_of(&sim.world, FormId(b)), fnv_game::remote_talk::REACH as f32).ok()?))).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(b, _)| b)
        });
        let Some(banker) = banker.filter(|b| t.bankers.contains_key(b)) else {
            info!("terminals: {who} asked for the bank: no banker within reach");
            tell(lang::text(&l, "bank.no-banker", &[]));
            continue;
        };
        if let Some(why) = banker_check(&sim.world, rt, actor, banker) {
            info!("terminals: {who} at the banker {banker:08X}: {why}");
            tell(lang::text(&l, why, &[]));
            continue;
        }
        if settings.rules.no_combat && crate::online::server::combat_lock::fighting(id) {
            tell(lang::text(&l, "bank.combat", &[]));
            continue;
        }
        info!("terminals: {who} talks to the banker {banker:08X} ({}): its screen", t.bankers[&banker].bank);
        link.send_to(id, repl::pack_term(&Term::Show { reference: banker }));
    }
    for (id, m) in heard {
        let (reference, page_no, asked, serial) = match m {
            Term::Open { reference } => (reference, None, Asked::Open, 0),
            Term::Choose { reference, page, row, serial } => (reference, Some(page), Asked::Row(row), serial),
            Term::Amount { reference, page, value, serial } => (reference, Some(page), Asked::Amount(value), serial),
            Term::Close { reference } => {
                t.open.remove(&(id, reference));
                continue;
            }
            // A trip between travel points: `travel_points`' (§26.212).
            Term::Travel { from, to } => {
                t.travels.push((id, from, to));
                continue;
            }
            // For the scripts' own things (`nvf.world.use`, §26.303).
            Term::Used { reference } => {
                super::scripting::used(id, reference);
                continue;
            }
            Term::Remote { .. } | Term::Page(_) | Term::Show { .. } | Term::OpenContainer { .. } | Term::Points { .. } | Term::Talkers { .. } => continue,
        };
        let who = sessions.name(id).unwrap_or("?").to_string();
        let l = lang_of(id);
        let l = l.as_str();
        let send = |p: TermPage| {
            link.send_to(id, repl::pack_term(&Term::Page(p)));
        };
        // A command heard before (its copy, §26.46): answered as the first, not made again;
        // one not yet kept is answered once it is.
        let key = Key { session: id, kind: "bank", serial };
        if let Some(e) = (serial != 0).then(|| persist.ops.seen(&key)).flatten() {
            info!("terminals: {who}'s bank #{serial} heard again: {:?}, not made again", e.state);
            // Not kept yet: its answer goes once it is; refused: answered then.
            if let (super::server::ops::State::Saved, Some(b)) = (&e.state, &e.reply) {
                link.send_to(id, b.clone());
            }
            continue;
        }
        let banker = t.bankers.get(&reference).cloned();
        // A capture point's: its screen shuts, `captures` shows its window (§26.293).
        if capture_terms.contains(&reference) && !t.refs.contains(&reference) && banker.is_none() {
            send(closing(reference));
            if matches!(asked, Asked::Open) {
                t.captures.push((id, reference));
            }
            continue;
        }
        // A script's terminal: its screen shuts, the script hears the use within reach.
        if let Some((name, package)) = script_terms.get(&reference).filter(|_| !t.refs.contains(&reference) && banker.is_none()) {
            send(closing(reference));
            let (Some(actor), true, Asked::Open) = (online_state.peers.stand_in(id), sessions.live(id), &asked) else { continue };
            if let Some(why) = out_of_reach(&sim.world, actor, reference) {
                info!("terminals: {who} used lua[{package}]'s terminal {name} ({reference:08X}): {why}");
                link.send_to(id, repl::pack_notice(&lang::text(l, why, &[])));
                continue;
            }
            info!("terminals: {who} used lua[{package}]'s terminal {name} ({reference:08X})");
            super::scripting::emit(nvf_lua::Event::Activate { who: super::scripting::who_in(&online_state.peers, &sessions, id), package: package.clone(), reference: name.clone() });
            continue;
        }
        if !t.refs.contains(&reference) && banker.is_none() {
            info!("terminals: {who} asked {reference:08X}, not one of the server's terminals");
            send(closing(reference));
            continue;
        }
        let actor = online_state.peers.stand_in(id);
        let account = chars.characters.public_of(id);
        let (Some(actor), Some(account), true) = (actor, account, sessions.live(id)) else {
            send(closing(reference));
            continue;
        };
        // The players on the server, for the recipients' page: account and name.
        let online: Vec<(u32, String)> = sessions.iter().filter(|e| e.closing.is_none() && e.id != id).filter_map(|e| chars.characters.public_of(e.id).map(|a| (a, chars.characters.banks.name_of(a)))).collect();
        // The player's faction as this command found it (§26.135).
        let mine = factions.mine(account);
        // And its property (§26.290).
        let property = housing.property(&chars.characters.banks, &sim.world, account);
        // What the page shows, read now.
        let seen = |chars: &mut crate::online::ServerCharacters, world: &mut fnv_sim::World<'_>, at: At, screen: &mut Screen| -> Seen {
            let banks = &mut chars.characters.banks;
            let (balance, frozen, name) = (banks.balance(account), banks.frozen(account), banks.name_of(account));
            let to = match at {
                At::Pick(Move::Transfer(to)) | At::Amount(Move::Transfer(to)) | At::Confirm(to, _) => Some((banks.name_of(to), banks.balance(to))),
                _ => None,
            };
            let left_today = (settings.daily_limit > 0).then(|| settings.daily_limit - banks.sent_within(account, 86_400).0);
            let mut choices = Vec::new();
            if at == At::Recipients {
                let mut list: Vec<u32> = online.iter().map(|(a, _)| *a).collect();
                for r in banks.recipients(account) {
                    if !list.contains(&r) && r != account {
                        list.push(r);
                    }
                }
                list.truncate(RECIPIENTS);
                choices = list.iter().map(|a| banks.name_of(*a)).collect();
                screen.recipients = list;
            }
            // A house's guests, or the players on the server who are none of them.
            let mut more = false;
            if let (At::Guests(_, p) | At::Invite(_, p), Some(guests)) = (at, at.home().and_then(|i| property.as_ref()?.home(i)).map(|h| h.guests.clone())) {
                let mut list = guests.clone();
                if matches!(at, At::Invite(..)) {
                    list = online.iter().filter(|(a, _)| guests.iter().all(|g| g.0 != *a)).cloned().collect();
                    list.sort_by_key(|(a, n)| (n.to_lowercase(), *a));
                }
                let (shown, others) = names_page(&list, p);
                choices = shown.iter().map(|g| g.1.clone()).collect();
                screen.recipients = shown.iter().map(|g| g.0).collect();
                more = others;
            }
            let mut live = Live { world, kept: &mut chars.characters, actors: actors.clone() };
            let held = live.inventory(Holder::Player(id)).map_or(0, |i| i64::from(i.free_count(FormId(CAPS))));
            let greeting = banker.as_ref().map(|b| greeting(l, &b.bank, &b.shown, &name));
            let bank = banker.as_ref().map_or_else(|| settings.name.clone(), |b| b.shown.clone());
            Seen { name, bank, balance, held, frozen, rules: settings.rules, to, choices, more, left_today, greeting, faction: mine.clone(), property: property.clone() }
        };
        let statement = |chars: &crate::online::ServerCharacters| chars.characters.banks.recent(account, STATEMENT);
        let n = t.page_number();
        let screen = t.open.entry((id, reference)).or_insert(Screen { at: At::Main, page: 0, result: String::new(), recipients: Vec::new() });
        let refuse = |screen: &mut Screen, why: &str, chars: &mut crate::online::ServerCharacters, world: &mut fnv_sim::World<'_>| {
            screen.page = n;
            screen.result = why.to_string();
            let s = seen(chars, world, screen.at, screen);
            send(page(screen.at, n, reference, &s, why, &statement(chars), l));
        };
        if !chars.characters.banks.loaded {
            refuse(screen, &lang::text(l, "bank.closed", &[]), chars, &mut sim.world);
            continue;
        }
        let why = match &banker {
            Some(_) => banker_check(&sim.world, rt, actor, reference),
            None => out_of_reach(&sim.world, actor, reference),
        };
        if let Some(why) = why {
            info!("terminals: {who} at {reference:08X}: {why}");
            refuse(screen, &lang::text(l, why, &[]), chars, &mut sim.world);
            continue;
        }
        if t.last.get(&id).is_some_and(|l| now.duration_since(*l) < GAP) {
            refuse(screen, &lang::text(l, "bank.one-at-a-time", &[]), chars, &mut sim.world);
            continue;
        }
        t.last.insert(id, now);
        // A choice on a page the server no longer shows: the page again.
        if page_no.is_some_and(|p| p != screen.page) {
            let r = screen.result.clone();
            refuse(screen, &r, chars, &mut sim.world);
            continue;
        }
        // The house its page is of went (lost, given back) since: the property's page.
        if screen.at.home().is_some_and(|i| property.as_ref().is_none_or(|p| p.home(i).is_none())) {
            screen.at = if property.is_some() { At::Property } else { At::Main };
            refuse(screen, &lang::text(l, "property.gone", &[]), chars, &mut sim.world);
            continue;
        }
        let rules = settings.rules;
        // The names as the page the choice was made on listed them (`seen` lists them anew).
        let listed = screen.recipients.clone();
        // What the choice asks of the player's property (§26.290).
        let mut home_ask: Option<(u16, HomeAsk)> = None;
        let held_now = seen(chars, &mut sim.world, screen.at, screen);
        // What the choice is: a page to go to, an amount to move, or out.
        let mv: Option<(Move, i64)> = match (asked, screen.at) {
            (Asked::Open, _) => {
                info!("terminals: {who} opens the bank at {reference:08X} (balance {})", held_now.balance);
                screen.at = At::Main;
                screen.result.clear();
                None
            }
            (Asked::Row(repl::TERM_BACK), At::Main) => {
                t.open.remove(&(id, reference));
                send(closing(reference));
                continue;
            }
            (Asked::Row(repl::TERM_BACK), at) => {
                screen.at = at.before();
                screen.result.clear();
                None
            }
            (Asked::Row(row), At::Main) => {
                screen.result.clear();
                match main_rows(banker.is_some(), mine.is_some(), property.is_some()).get(usize::from(row)).copied().unwrap_or(MainRow::Exit) {
                    MainRow::Deposit => screen.at = At::Pick(Move::Deposit),
                    MainRow::Withdraw => screen.at = At::Pick(Move::Withdraw),
                    MainRow::Transfer => screen.at = At::Recipients,
                    MainRow::Statement => screen.at = At::Statement,
                    MainRow::Treasury => screen.at = At::Faction,
                    MainRow::Property => screen.at = At::Property,
                    // A banker's vault, the player's own or its faction's: its bank's vault
                    // container near the banker opens.
                    row @ (MainRow::Vault | MainRow::FactionVault) if banker.is_some() => {
                        let b = banker.as_ref().expect("a banker");
                        let faction = if row == MainRow::FactionVault { mine.as_ref() } else { None };
                        match vault_near(&sim.world, rt, &chars.characters.banks, reference, &b.bank) {
                            Some(c) => {
                                match faction {
                                    Some(f) => {
                                        info!("terminals: {who} opens the vault of the faction {} at {} through the banker {reference:08X}: container {c:08X}", f.name, b.bank);
                                        online_state.stash.faction_vaults.insert((id, c), f.id);
                                    }
                                    None => {
                                        info!("terminals: {who} opens its vault at {} through the banker {reference:08X}: container {c:08X}", b.bank);
                                        online_state.stash.faction_vaults.remove(&(id, c));
                                    }
                                }
                                online_state.stash.by_banker.insert((id, c), reference);
                                t.open.remove(&(id, reference));
                                send(closing(reference));
                                link.send_to(id, repl::pack_term(&Term::OpenContainer { reference: c }));
                                continue;
                            }
                            None => {
                                info!("terminals: {who} asked for its vault at {}: no vault container near the banker {reference:08X}", b.bank);
                                screen.result = lang::text(l, "bank.no-vault", &[]);
                            }
                        }
                    }
                    _ => {
                        t.open.remove(&(id, reference));
                        send(closing(reference));
                        continue;
                    }
                }
                None
            }
            (Asked::Row(row), At::Faction) => {
                screen.result.clear();
                match row {
                    0 => screen.at = At::Pick(Move::FactionIn),
                    1 if mine.as_ref().is_some_and(|f| f.may_take) => screen.at = At::Pick(Move::FactionOut),
                    1 => screen.result = lang::text(l, "bank.faction-no-take", &[]),
                    _ => screen.at = At::Main,
                }
                None
            }
            (Asked::Row(row), At::Property) => {
                screen.result.clear();
                let homes = property.as_ref().map(|p| p.homes.as_slice()).unwrap_or_default();
                match (usize::from(row), homes.len()) {
                    (r, n) if r < n => screen.at = At::Home(homes[r].id),
                    (r, n) if r == n => screen.at = At::ForSale,
                    (r, n) if r == n + 1 => home_ask = Some((0, HomeAsk::Claim)),
                    _ => screen.at = At::Main,
                }
                None
            }
            (Asked::Row(row), At::Home(i)) => {
                screen.result.clear();
                let rows = held_now.home(i).map(|h| home_rows(h, held_now.held)).unwrap_or_default();
                match rows.get(usize::from(row)).filter(|r| r.1).map(|r| r.0) {
                    Some(HomeRow::PutIn) => screen.at = At::Pick(Move::HomeIn(i)),
                    Some(HomeRow::Guests) => screen.at = At::Guests(i, 0),
                    Some(HomeRow::Restore) => home_ask = Some((i, HomeAsk::Restore)),
                    Some(HomeRow::Sell) => screen.at = At::Sell(i),
                    Some(HomeRow::Back) => screen.at = At::Property,
                    None => {}
                }
                None
            }
            (Asked::Row(row), At::Sell(i)) => {
                screen.result.clear();
                match row {
                    0 if held_now.frozen => screen.result = lang::text(l, "bank.refused-frozen", &[]),
                    0 => home_ask = Some((i, HomeAsk::Sell)),
                    _ => screen.at = At::Home(i),
                }
                None
            }
            (Asked::Row(row), at @ (At::Guests(i, p) | At::Invite(i, p))) => {
                screen.result.clear();
                let inviting = matches!(at, At::Invite(..));
                let row = usize::from(row);
                // The rows under the names: More, Invite (of the guests' page), Back.
                let under = row.checked_sub(listed.len()).map(|u| u + usize::from(!held_now.more));
                match (listed.get(row).copied(), under) {
                    (Some(who), _) if inviting => home_ask = Some((i, HomeAsk::Invite(who, session_of(chars, &sessions, who)))),
                    (Some(who), _) => home_ask = Some((i, HomeAsk::Remove(who))),
                    (None, Some(0)) => {
                        let guests = held_now.home(i).map_or(0, |h| h.guests.len());
                        screen.at = if inviting { At::Invite(i, names_after(online.iter().filter(|(a, _)| held_now.home(i).is_none_or(|h| h.guests.iter().all(|g| g.0 != *a))).count(), p)) } else { At::Guests(i, names_after(guests, p)) };
                    }
                    (None, Some(1)) if !inviting => screen.at = At::Invite(i, 0),
                    _ => screen.at = at.before(),
                }
                None
            }
            (Asked::Row(row), At::Recipients) => {
                screen.result.clear();
                screen.at = match screen.recipients.get(usize::from(row)) {
                    Some(to) => At::Pick(Move::Transfer(*to)),
                    None => At::Main,
                };
                None
            }
            (Asked::Row(row), At::Pick(m)) => {
                let max = held_now.max(m);
                let presets = offered(max);
                let row = usize::from(row);
                let chosen = if row < presets.len() {
                    Some(presets[row])
                } else if row == presets.len() {
                    Some(max)
                } else if row == presets.len() + 1 {
                    screen.at = At::Amount(m);
                    screen.result.clear();
                    None
                } else {
                    screen.at = At::Pick(m).before();
                    screen.result.clear();
                    None
                };
                match (chosen, m) {
                    // A transfer is shown with its fee before it is made.
                    (Some(a), Move::Transfer(to)) => {
                        screen.at = At::Confirm(to, a);
                        screen.result.clear();
                        None
                    }
                    (Some(a), m) => Some((m, a)),
                    (None, _) => None,
                }
            }
            (Asked::Amount(v), At::Amount(Move::Transfer(to)) | At::Pick(Move::Transfer(to))) => {
                screen.at = At::Confirm(to, i64::from(v));
                screen.result.clear();
                None
            }
            (Asked::Amount(v), At::Amount(m) | At::Pick(m)) => Some((m, i64::from(v))),
            (Asked::Row(0), At::Confirm(to, a)) => Some((Move::Transfer(to), a)),
            (Asked::Row(_), At::Confirm(to, _)) => {
                screen.at = At::Pick(Move::Transfer(to));
                screen.result.clear();
                None
            }
            _ => {
                let r = screen.result.clone();
                refuse(screen, &r, chars, &mut sim.world);
                continue;
            }
        };
        if let Some((Move::HomeIn(i), amount)) = mv {
            home_ask = Some((i, HomeAsk::PutIn(amount)));
        }
        // The player's property (§26.290): the houses' own move, its page again.
        if let Some((i, ask)) = home_ask {
            if settings.rules.no_combat && crate::online::server::combat_lock::fighting(id) {
                refuse(screen, &lang::text(l, "bank.combat", &[]), chars, &mut sim.world);
                continue;
            }
            let said = match Round::new(link, langs, actors.clone(), chars, persist, &mut sim.world) {
                Some(mut round) => housing.at_bank(&mut round, &By { s: id, account, who: &who, lang: l }, i, ask),
                None => Err(lang::text(l, "property.not-done", &[])),
            };
            info!("terminals: {who} asks of its property at {reference:08X}: {ask:?}: {}", match &said {
                Ok(_) => "done".to_string(),
                Err(why) => format!("refused: {why}"),
            });
            if said.is_ok() {
                screen.at = match ask {
                    HomeAsk::PutIn(_) | HomeAsk::Restore => At::Home(i),
                    HomeAsk::Sell | HomeAsk::Claim => At::Property,
                    HomeAsk::Invite(..) | HomeAsk::Remove(_) => At::Guests(i, 0),
                };
            }
            screen.page = n;
            screen.result = match said {
                Ok(t) | Err(t) => t,
            };
            // The page as the property is now.
            let mut s = seen(chars, &mut sim.world, screen.at, screen);
            s.property = housing.property(&chars.characters.banks, &sim.world, account);
            if let (At::Guests(i, p), true) = (screen.at, s.property.is_some()) {
                let list = s.home(i).map(|h| h.guests.clone()).unwrap_or_default();
                let (shown, others) = names_page(&list, p);
                (s.choices, s.more) = (shown.iter().map(|g| g.1.clone()).collect(), others);
                screen.recipients = shown.iter().map(|g| g.0).collect();
            }
            send(page(screen.at, n, reference, &s, &screen.result, &statement(chars), l));
            continue;
        }
        let Some((m, amount)) = mv else {
            let (at, r) = (screen.at, screen.result.clone());
            screen.page = n;
            let s = seen(chars, &mut sim.world, at, screen);
            send(page(at, n, reference, &s, &r, &statement(chars), l));
            continue;
        };
        if settings.rules.no_combat && crate::online::server::combat_lock::fighting(id) {
            refuse(screen, &lang::text(l, "bank.combat", &[]), chars, &mut sim.world);
            continue;
        }
        // The faction's treasury (§26.135): the factions' own move, its page again.
        if matches!(m, Move::FactionIn | Move::FactionOut) {
            let put = m == Move::FactionIn;
            let caps = u32::try_from(amount).unwrap_or(0);
            let said = factions.bank_move(chars, persist, &mut sim.world, actors.clone(), id, &who, caps, put);
            info!("terminals: {who} {} {amount} caps {} its faction's treasury at {reference:08X}: {}", if put { "puts" } else { "takes" }, if put { "into" } else { "out of" }, match &said {
                Ok(_) => "done".to_string(),
                Err(why) => format!("refused: {why}"),
            });
            screen.at = if said.is_ok() { At::Faction } else { screen.at };
            screen.page = n;
            screen.result = match said {
                Ok(t) | Err(t) => t,
            };
            let mut s = seen(chars, &mut sim.world, screen.at, screen);
            s.faction = factions.mine(account);
            send(page(screen.at, n, reference, &s, &screen.result, &statement(chars), l));
            continue;
        }
        let base = held_now;
        let result = |d: &Done| -> String {
            let key = match m {
                Move::Deposit => "bank.deposited",
                Move::Withdraw if d.quote.fee > 0 => "bank.withdrew-fee",
                Move::Withdraw => "bank.withdrew",
                Move::Transfer(_) | Move::FactionIn | Move::FactionOut | Move::HomeIn(_) => "bank.sent",
            };
            let to = base.to.as_ref().map_or_else(String::new, |t| t.0.clone());
            lang::text(l, key, &[("credit", &d.quote.credit), ("amount", &d.quote.amount), ("fee", &d.quote.fee), ("balance", &d.balance), ("name", &to)])
        };
        let reply = |d: &Done| {
            let s = Seen { balance: d.balance, held: d.held, name: base.name.clone(), bank: base.bank.clone(), frozen: base.frozen, rules: base.rules, to: None, choices: Vec::new(), more: false, left_today: None, greeting: base.greeting.clone(), faction: base.faction.clone(), property: base.property.clone() };
            Some(repl::pack_term(&Term::Page(page(At::Main, n, reference, &s, &result(d), &[], l))))
        };
        let outcome = match m {
            Move::Transfer(to) => {
                let to_session = session_of(chars, &sessions, to).map(|s| (s, lang_of(s)));
                let ask = Send { id, who: &who, account, to, amount, key, frozen: base.frozen };
                transfer(ask, &settings, chars, persist, &mut sim.world, actors.clone(), to_session, reply)
            }
            _ => {
                let kind = if m == Move::Deposit { Kind::Deposit } else { Kind::Withdraw };
                let ask = Ask { kind, amount, account, player: Some(id), who: who.clone(), other: format!("{reference:08X}"), key: Some(key), frozen: base.frozen, from_name: String::new() };
                let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: actors.clone() };
                bank::bank_op(&mut persist.ops, &mut live, &rules, ask, reply).inspect(|done| chars.characters.banks.noted(&done.lines)).map_err(Before::Refused)
            }
        };
        let what = match m {
            Move::Deposit => "deposit",
            Move::Withdraw => "withdrawal",
            Move::Transfer(_) | Move::FactionIn | Move::FactionOut | Move::HomeIn(_) => "transfer",
        };
        match outcome {
            Ok(done) => {
                chars.characters.recount(id, CAPS);
                info!("terminals: {who} {} {} at {reference:08X}: balance {}, caps on the character {}", match m { Move::Deposit => "deposits", Move::Withdraw => "withdraws", Move::Transfer(_) | Move::FactionIn | Move::FactionOut | Move::HomeIn(_) => "transfers" }, done.quote.amount, done.balance, done.held);
                screen.at = At::Main;
                screen.page = n;
                screen.result.clear();
            }
            Err(Before::Refused(Refused::Repeat)) => {
                let r = screen.result.clone();
                refuse(screen, &r, chars, &mut sim.world);
            }
            Err(why) => {
                info!("terminals: {who}'s {what} of {amount} refused: {}", match &why {
                    Before::Refused(r) => r.to_string(),
                    Before::Limit(left) => format!("over the daily limit ({left} left)"),
                });
                refuse(screen, &why.text(l), chars, &mut sim.world);
            }
        }
    }
}

/// Why `actor` cannot use banker `b` now, if it cannot ([`banker_refusal`]).
pub(super) fn banker_check(world: &fnv_sim::World<'_>, rt: Option<&nvf_play::script::Runtime>, actor: FormId, b: u32) -> Option<&'static str> {
    use super::server::checks::spot_of;
    let dead = rt.is_some_and(|rt| rt.game.is_dead(FormId(b)));
    let fighting = rt.is_some_and(|rt| rt.game.awareness.state(FormId(b)).in_combat());
    banker_refusal(spot_of(world, actor), spot_of(world, FormId(b)), stands(world, b), dead, fighting)
}

/// The vault container of `bank` nearest banker `banker`, in its cell (a plugin's
/// `NVFBankVault...`, one `bank vault-place` put down, one of the banker's cell).
pub(super) fn vault_near(world: &fnv_sim::World<'_>, rt: Option<&nvf_play::script::Runtime>, banks: &bank::Banks, banker: u32, bank: &str) -> Option<u32> {
    use super::server::checks::spot_of;
    let rt = rt?;
    let here = spot_of(world, FormId(banker))?;
    let cell = world.peek(FormId(banker)).and_then(|s| s.cell).or_else(|| world.placed.get(FormId(banker)).and_then(|p| p.cell));
    let mut near: Vec<u32> = cell.and_then(|c| world.placed.by_cell.get(&c)).into_iter().flatten().map(|r| r.0).collect();
    near.extend(banks.placed_vaults.keys().chain(banks.cell_vaults.keys()));
    near.sort_unstable();
    near.dedup();
    near.into_iter()
        .filter(|c| stands(world, *c) && super::stash::vault_of(world, rt, banks, *c).is_some_and(|b| b.eq_ignore_ascii_case(bank)))
        .filter_map(|c| {
            let (s, p) = spot_of(world, FormId(c))?;
            (s == here.0).then(|| (c, (0..3).map(|i| (p[i] - here.1[i]).powi(2)).sum::<f32>()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(c, _)| c)
}

/// The bankers (module notes) and the vaults of their cells, from the world's references,
/// `[bank] bankers` and the ones `bank banker` named.
pub(super) fn make_bankers(world: &fnv_sim::World<'_>, rt: &nvf_play::script::Runtime, banks: &bank::Banks, settings: &bank::Settings) -> (BTreeMap<u32, Banker>, BTreeMap<u32, String>) {
    let data = &rt.game.data;
    let actor = |base: FormId| matches!(world.forms.sig(base).as_ref(), Some(b"NPC_" | b"CREA"));
    let cell_of = |r: FormId| world.peek(r).and_then(|s| s.cell).or_else(|| world.placed.get(r).and_then(|p| p.cell));
    // A bank of a cell: named by the cell's Editor ID, shown by the cell's own name.
    let of_cell = |r: FormId| -> Option<(String, Option<String>)> {
        let c = cell_of(r)?;
        let edid = data.edid_of.get(&c)?;
        Some((bank::bank_of_cell(edid), world.forms.get(c).and_then(|f| f.name.clone())))
    };
    let mut out: BTreeMap<u32, Banker> = BTreeMap::new();
    let add = |out: &mut BTreeMap<u32, Banker>, r: FormId, bank: Option<String>, source: &'static str| {
        let (bank, cell_name) = match bank {
            Some(b) => (b, None),
            None => match of_cell(r) {
                Some((b, n)) => (b, n),
                None => {
                    warn!("terminals: the banker {r} has no bank: its cell has no Editor ID (name one: [bank] bankers = [\"<Editor ID>=NVFBankVault<Bank>\"])");
                    return;
                }
            },
        };
        let shown = bank::bank_shown(&bank, cell_name.as_deref(), settings);
        out.insert(r.0, Banker { bank, shown, source });
    };
    // A plugin's: by Editor ID (`NVFBanker...`), the reference's before its base's.
    let config: Vec<(String, Option<String>)> = settings.bankers.iter().map(|e| bank::banker_entry(e)).collect();
    for (r, p) in &world.placed.refs {
        if !actor(p.base) {
            continue;
        }
        let base_edid = data.edid_of.get(&p.base).map(String::as_str);
        let esp = [p.edid.as_deref(), base_edid].into_iter().flatten().find(|e| e.len() >= bank::ESP_BANKER.len() && e.get(..bank::ESP_BANKER.len()).is_some_and(|h| h.eq_ignore_ascii_case(bank::ESP_BANKER)));
        if let Some(e) = esp {
            add(&mut out, *r, bank::bank_of_banker_edid(e), "esp");
            continue;
        }
        // `[bank] bankers`: a reference's Editor ID, or its base's (every reference of it).
        let named = config.iter().find(|(n, _)| p.edid.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(n)) || base_edid.is_some_and(|e| e.eq_ignore_ascii_case(n)));
        if let Some((_, b)) = named {
            add(&mut out, *r, b.clone(), "config");
        }
    }
    for (n, _) in &config {
        if !data.edids.contains_key(&n.to_ascii_lowercase()) {
            warn!("terminals: [bank] bankers names {n:?}, no form of the load order");
        }
    }
    // `bank banker`'s: only an actor there now (one made at run time and not kept over a
    // restart is gone; its number is not taken for another's).
    for (r, b) in &banks.placed_bankers {
        let base = world.peek(FormId(*r)).filter(|s| !s.deleted()).map(|s| s.base).or_else(|| world.placed.get(FormId(*r)).map(|p| p.base));
        match base.filter(|b| actor(*b)) {
            Some(_) => add(&mut out, FormId(*r), Some(b.clone()), "placed"),
            None => warn!("terminals: the banker {r:08X} (bank banker, {b}) is not an actor of the world now: left out (bank banker-remove {r:08X})"),
        }
    }
    // The vaults of the bankers' cells: a `vault-base` container there, when the cell's
    // bankers are of one bank.
    let mut cell_vaults = BTreeMap::new();
    if settings.banker_cell_vaults {
        let base = super::terminals::reference_named(&rt.game, &settings.vault_base).map(FormId);
        let mut cells: BTreeMap<FormId, Vec<&str>> = BTreeMap::new();
        for (r, b) in &out {
            if let Some(c) = cell_of(FormId(*r)) {
                cells.entry(c).or_default().push(b.bank.as_str());
            }
        }
        for (cell, list) in cells {
            if list.iter().any(|b| !b.eq_ignore_ascii_case(list[0])) {
                warn!("terminals: the bankers of cell {cell} are of {} banks: its containers are not vaults", list.len());
                continue;
            }
            for r in world.placed.by_cell.get(&cell).into_iter().flatten() {
                if base.is_some_and(|b| world.placed.get(*r).is_some_and(|p| p.base == b)) {
                    cell_vaults.insert(r.0, list[0].to_string());
                }
            }
        }
    }
    (out, cell_vaults)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_game::online::bank::Rules;

    /// §26.105: a banker is used only standing there, alive, not fighting, within reach in
    /// the player's space.
    #[test]
    fn a_banker_dead_fighting_gone_or_far_is_refused() {
        let room = Some(FormId(0x0300_0800));
        let at = |x: f32| Some((room, [x, 0.0, 0.0]));
        assert_eq!(banker_refusal(at(0.0), at(200.0), true, false, false), None);
        assert_eq!(banker_refusal(at(0.0), at(200.0), true, true, false), Some("bank.banker-dead"));
        assert_eq!(banker_refusal(at(0.0), at(200.0), true, false, true), Some("bank.banker-busy"));
        assert_eq!(banker_refusal(at(0.0), at(200.0), false, false, false), Some("bank.banker-gone"));
        assert_eq!(banker_refusal(at(0.0), at(5000.0), true, false, false), Some("bank.banker-far"));
        // Another space: as far as can be.
        assert_eq!(banker_refusal(at(0.0), Some((Some(FormId(0x0300_08F2)), [0.0; 3])), true, false, false), Some("bank.banker-far"));
        assert_eq!(banker_refusal(None, at(0.0), true, false, false), Some("bank.banker-far"));
    }

    /// §26.105: a banker's main page: its greeting over it, the vault's row before Exit; a
    /// terminal's has neither.
    #[test]
    fn a_bankers_page_greets_and_offers_the_vault() {
        let seen = |greeting: Option<&str>| Seen { name: "Benny".into(), bank: "Goodsprings Bank".into(), balance: 10, held: 5, frozen: false, rules: Rules::default(), to: None, choices: Vec::new(), left_today: None, greeting: greeting.map(str::to_string), faction: None, more: false, property: None };
        let p = page(At::Main, 3, 7, &seen(Some("Welcome, Benny.")), "", &[], "en");
        assert_eq!(p.body.first().map(String::as_str), Some("Welcome, Benny."));
        assert_eq!(p.header, vec!["Goodsprings Bank".to_string()]);
        assert_eq!(p.rows.len(), 6);
        assert_eq!(p.rows[4].0, lang::text("en", "bank.menu-vault", &[]));
        let p = page(At::Main, 3, 7, &seen(None), "", &[], "en");
        assert_eq!(p.rows.len(), 5);
        assert!(!p.body.iter().any(|l| l.contains("Welcome")));
        // One of a faction (§26.135): the treasury's row, and a banker's the faction's vault.
        let mine = super::super::factions::Mine { id: 1, name: "Khans".into(), rank: super::super::factions::MEMBER, treasury: 300, may_take: false, ledger: vec!["today - Ann put in 300 caps".into()] };
        let of = |greeting: Option<&str>| Seen { faction: Some(mine.clone()), ..seen(greeting) };
        let p = page(At::Main, 3, 7, &of(Some("Welcome, Benny.")), "", &[], "en");
        let labels: Vec<&str> = p.rows.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(labels[4..], [lang::text("en", "bank.menu-vault", &[]), lang::text("en", "bank.menu-faction", &[]), lang::text("en", "bank.menu-faction-vault", &[]), lang::text("en", "bank.menu-exit", &[])]);
        let p = page(At::Main, 3, 7, &of(None), "", &[], "en");
        assert_eq!((p.rows.len(), p.rows[4].0.clone()), (6, lang::text("en", "bank.menu-faction", &[])));
        assert_eq!(main_rows(false, true, false), [MainRow::Deposit, MainRow::Withdraw, MainRow::Transfer, MainRow::Statement, MainRow::Treasury, MainRow::Exit]);
        // Its page: the sum, the ins and outs; a member puts in and takes nothing out.
        let p = page(At::Faction, 4, 7, &of(None), "", &[], "en");
        assert!(p.body.iter().any(|l| l.contains("Khans")) && p.body.iter().any(|l| l.contains("300")));
        assert_eq!(p.body.last().map(String::as_str), Some("today - Ann put in 300 caps"));
        assert!(p.note.is_empty(), "a note would stand in the rows' place");
        assert_eq!(p.rows.iter().map(|r| r.1).collect::<Vec<_>>(), [true, false, true]);
        let officer = Seen { faction: Some(super::super::factions::Mine { may_take: true, ..mine.clone() }), ..seen(None) };
        assert_eq!((officer.max(Move::FactionOut), officer.max(Move::FactionIn), of(None).max(Move::FactionOut)), (300, 5, 0));
        assert_eq!(page(At::Faction, 4, 7, &officer, "", &[], "en").rows.iter().map(|r| r.1).collect::<Vec<_>>(), [true, true, true]);
        let g = greeting("ru", "NVFBankVaultBank", "Банк Гудспрингса", "Бенни");
        assert!(g.contains("Банк Гудспрингса") && g.contains("Бенни"), "{g}");
    }

    /// §26.290: on a server with houses the main page has Property; its pages, a house's
    /// rows, and every page's lines within what a page carries, in both languages.
    #[test]
    fn a_players_property_is_a_page_of_the_bank() {
        use crate::online::server::housing::{Home, Offer, Property};
        let home = Home { id: 4, title: "Goodsprings House".into(), upkeep: 2000, behind: false, days: 21, account: 4000, most: 8000, guests: (1..=12).map(|i| (i, format!("Guest {i}"))).collect(), hidden: 2, refund: 20_000 };
        let property = Property { homes: vec![home.clone()], for_sale: vec![Offer { title: "Goodsprings House".into(), price: 40_000, upkeep: 2000, count: 11 }], period: 7, lost_days: 30, waiting: 3 };
        let seen = |property: Option<Property>, held: i64| Seen { name: "Benny".into(), bank: "Bank".into(), balance: 10, held, frozen: false, rules: Rules::default(), to: None, choices: vec!["Ann".into()], more: true, left_today: None, greeting: None, faction: None, property };
        let mine = seen(Some(property.clone()), 5000);
        assert_eq!(main_rows(false, false, true)[4..], [MainRow::Property, MainRow::Exit]);
        assert_eq!(page(At::Main, 1, 7, &mine, "", &[], "en").rows[4].0, lang::text("en", "property.menu", &[]));
        let p = page(At::Property, 1, 7, &mine, "", &[], "en");
        assert_eq!((p.rows.len(), p.rows[0].0.as_str(), p.rows[2].1), (4, "Goodsprings House", true));
        // The most put in: what the account has room for, or what the player carries.
        assert_eq!((mine.max(Move::HomeIn(4)), seen(Some(property.clone()), 300).max(Move::HomeIn(4)), mine.max(Move::HomeIn(5))), (4000, 300, 0));
        assert_eq!(home_rows(&home, 1).iter().map(|r| r.0).collect::<Vec<_>>(), [HomeRow::PutIn, HomeRow::Guests, HomeRow::Restore, HomeRow::Sell, HomeRow::Back]);
        assert!(!home_rows(&home, 0)[0].1 && !home_rows(&Home { account: 8000, ..home.clone() }, 1)[0].1);
        assert_eq!(home_rows(&Home { upkeep: 0, hidden: 0, ..home.clone() }, 1).len(), 3);
        // A sale says what is given back, its account with it.
        assert!(page(At::Sell(4), 1, 7, &mine, "", &[], "en").body.iter().any(|l| l.contains("24000")));
        assert_eq!(page(At::Guests(4, 0), 1, 7, &mine, "", &[], "en").rows.len(), 4);
        assert_eq!(page(At::Invite(4, 0), 1, 7, &mine, "", &[], "en").rows.len(), 3);
        for l in ["en", "ru"] {
            for at in [At::Property, At::ForSale, At::Home(4), At::Sell(4), At::Guests(4, 0), At::Invite(4, 0), At::Pick(Move::HomeIn(4)), At::Amount(Move::HomeIn(4))] {
                let p = page(at, 1, 7, &mine, "", &[], l);
                assert!(p.body.len() <= repl::TERM_LINES && p.rows.len() <= repl::TERM_LINES);
                for line in p.body.iter().chain(&p.note).chain(p.rows.iter().map(|r| &r.0)).chain([&p.result]) {
                    assert!(line.len() <= repl::TERM_LINE, "{l} {at:?}: {line:?} is {} bytes", line.len());
                }
            }
            for (key, with) in [("put-in", 8000), ("put-in-behind", 8000), ("not-put", 8000), ("not-done", 0), ("gone", 0), ("sold", 28_000), ("claimed", 1200), ("restored", 100), ("guests-full", 16)] {
                let t = lang::text(l, &format!("property.{key}"), &[("caps", &with), ("days", &28), ("max", &with), ("count", &with)]);
                assert!(t.len() <= repl::TERM_LINE && !t.contains("property.") && !t.contains('{'), "{l} {key}: {t:?} is {} bytes", t.len());
            }
        }
    }

    /// Each page's way back, and the names' pages.
    #[test]
    fn a_houses_pages_lead_back_and_its_names_go_round() {
        assert_eq!([At::Invite(4, 1), At::Guests(4, 1), At::Sell(4), At::Pick(Move::HomeIn(4)), At::Home(4), At::ForSale, At::Property].map(At::before), [At::Guests(4, 0), At::Home(4), At::Home(4), At::Home(4), At::Property, At::Property, At::Main]);
        assert_eq!([At::Amount(Move::Withdraw), At::Pick(Move::Transfer(1)), At::Confirm(1, 5), At::Statement].map(At::before), [At::Pick(Move::Withdraw), At::Recipients, At::Pick(Move::Transfer(1)), At::Main]);
        let names: Vec<u32> = (0..23).collect();
        assert_eq!((names_page(&names, 0), names_page(&names, 2)), ((&names[..10], true), (&names[20..], true)));
        assert_eq!((names_page(&names[..10], 0), names_page(&names[..0], 0)), ((&names[..10], false), (&names[..0], false)));
        assert_eq!([0, 1, 2].map(|p| names_after(23, p)), [1, 2, 0]);
        assert_eq!(names_after(10, 0), 0);
    }
}
