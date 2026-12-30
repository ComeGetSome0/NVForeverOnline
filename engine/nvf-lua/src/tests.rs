//! The host's rules, on packages written to a temporary folder.

use super::*;

/// A scripts folder of its own for one test, with `packages` (name, main.luau, package.toml).
fn folder(test: &str, packages: &[(&str, &str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("nvf-lua-test-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, main, manifest) in packages {
        let p = dir.join(name);
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("main.luau"), main).unwrap();
        if !manifest.is_empty() {
            std::fs::write(p.join("package.toml"), manifest).unwrap();
        }
    }
    dir
}

fn who(session: u64, name: &str) -> Who {
    Who { session, id: session as u32, character: format!("{name}-1"), name: name.into() }
}

fn one_player() -> View {
    View { players: vec![PlayerView { session: 7, slot: 1, id: 7, character: "ann-1".into(), name: "Ann".into(), account: "ann".into(), ready: true, level: 3, items: vec![("Caps001".into(), 40)], ..Default::default() }], ..Default::default() }
}

fn clock(uptime: f64) -> Clock {
    Clock { real: 1_800_000_000.0 + uptime, uptime, frame: (uptime * 30.0) as u64 }
}

/// A listener's actions come out with its package, in order; a tell needs no permission,
/// a give needs `items`.
#[test]
fn an_event_s_listener_asks_for_actions() {
    let dir = folder(
        "actions",
        &[(
            "greet",
            r#"
            nvf.on("player_ready", function(p)
              p:tell("Hello " .. p.name .. " (level " .. p.level .. ", " .. p:count("Caps001") .. " caps)")
              p:give("Caps001", 5, "welcome")
            end)
            "#,
            "permissions = [\"items\"]",
        )],
    );
    let mut h = Host::new(&dir, Limits::default());
    assert_eq!(h.load_all(), vec!["greet".to_string()]);
    h.set_view(one_player());
    h.emit(Event::PlayerReady { who: who(7, "Ann") });
    h.tick(clock(1.0), 8.0);
    let acts: Vec<Action> = h.take_actions().into_iter().map(|(p, _, a)| {
        assert_eq!(p, "greet");
        a
    }).collect();
    assert_eq!(acts, vec![Action::Tell { session: 7, text: "Hello Ann (level 3, 40 caps)".into() }, Action::Give { session: 7, item: "Caps001".into(), count: 5, why: "welcome".into() }]);
}

/// Without its permission an action is an error at its call (logged), and nothing is asked.
#[test]
fn an_action_without_its_permission_is_an_error() {
    let dir = folder("perm", &[("p", r#"nvf.on("player_ready", function(p) p:give("Caps001", 1) end)"#, "")]);
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    h.set_view(one_player());
    h.emit(Event::PlayerReady { who: who(7, "Ann") });
    h.tick(clock(1.0), 8.0);
    assert!(h.take_actions().is_empty());
    assert!(h.take_log().iter().any(|l| l.warn && l.text.contains("needs the permission \"items\"")));
}

/// An endless loop is cut at the call's limit; three failures in a minute turn the package
/// off and the admins are told; the server's frame goes on.
#[test]
fn an_endless_loop_is_cut_and_the_package_turned_off() {
    let dir = folder("loop", &[("spin", r#"nvf.on("chat", function() while true do end end)"#, "")]);
    let mut h = Host::new(&dir, Limits { budget: Duration::from_millis(50), call: Duration::from_millis(5), ..Limits::default() });
    h.load_all();
    h.set_view(one_player());
    for _ in 0..3 {
        h.emit(Event::Chat { who: who(7, "Ann"), channel: "all".into(), text: "hi".into() });
    }
    // The processor's time goes by ticks of about 16 ms: a frame's budget may hold only two
    // of the calls, the third then runs in the next frame.
    for t in 1..=3 {
        let start = Instant::now();
        h.tick(clock(f64::from(t)), 8.0);
        // On the clock, so with room for a machine busy with other work.
        assert!(start.elapsed() < Duration::from_secs(1), "the frame was held {:?}", start.elapsed());
    }
    let st = h.status();
    assert!(!st[0].on, "{st:?}");
    assert_eq!(st[0].cuts, 3);
    assert!(h.take_actions().iter().any(|(_, _, a)| matches!(a, Action::AdminNotice { .. })));
}

/// A call held up by the machine, not by its own work, is not cut (§26.214): past its time
/// on the clock but not of the processor's.
#[cfg(windows)]
#[test]
fn a_waiting_call_is_not_cut() {
    let cpu = thread_cpu().unwrap();
    let at = Instant::now();
    assert!(!Deadline { at, cpu: Some(cpu + Duration::from_secs(60)) }.over());
    assert!(Deadline { at, cpu: Some(cpu) }.over());
    assert!(Deadline { at, cpu: None }.over());
}

/// The sandbox: no io, no loadstring, the globals read-only for the library tables;
/// require reads only the package's own folder.
#[test]
fn the_sandbox_keeps_scripts_in() {
    let dir = folder(
        "sandbox",
        &[(
            "box",
            r#"
            assert(io == nil, "io")
            assert(loadstring == nil, "loadstring")
            assert(debug == nil, "debug")
            assert(not pcall(function() string.rep = nil end), "string is read-only")
            assert(not pcall(function() nvf.on = nil end), "nvf is read-only")
            assert(not pcall(require, "../other/main"), "no way out of the folder")
            local m = require("util")
            assert(m.twice(2) == 4)
            "#,
            "",
        )],
    );
    std::fs::write(dir.join("box").join("util.luau"), "return { twice = function(x) return x * 2 end }").unwrap();
    let mut h = Host::new(&dir, Limits::default());
    let loaded = h.load_all();
    let log = h.take_log();
    assert_eq!(loaded, vec!["box".to_string()], "{log:?}");
}

/// A hook answers each in turn; one that fails leaves the value as it was; a refusal ends
/// the round. No actions in a hook.
#[test]
fn hooks_answer_in_turn() {
    let dir = folder(
        "hooks",
        &[
            ("a", r#"nvf.hook("chat_filter", function(p, t) return (t:gsub("darn", "****")) end)"#, "permissions = [\"hooks\"]"),
            ("b", r#"nvf.hook("chat_filter", function(p, t) p:tell("x") return t end)"#, "permissions = [\"hooks\"]"),
            ("c", r#"nvf.hook("damage", function(a, v, n) return n * 2 end) nvf.hook("can_login", function(acc) if acc == "bad" then return false, "banned" end end)"#, "permissions = [\"hooks\"]"),
        ],
    );
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    h.set_view(one_player());
    let a = h.hook(&Hook::ChatFilter { who: who(7, "Ann"), channel: "all".into(), text: "darn it".into() });
    assert_eq!(a, Some(Answer::Text(Some("**** it".into()))));
    assert!(h.take_actions().is_empty());
    assert_eq!(h.hook(&Hook::Damage { attacker: who(7, "Ann"), victim: who(8, "Bob"), amount: 10.0 }), Some(Answer::Number(20.0)));
    assert_eq!(h.hook(&Hook::CanLogin { account: "bad".into(), address: "1.2.3.4".into() }), Some(Answer::Allow(Err("banned".into()))));
    assert_eq!(h.hook(&Hook::CanLogin { account: "good".into(), address: "1.2.3.4".into() }), Some(Answer::Allow(Ok(()))));
    assert_eq!(h.hook(&Hook::XpReward { who: who(7, "Ann"), amount: 5.0, why: "kill".into() }), None);
    assert!(h.hooks("damage") && !h.hooks("can_take"));
}

/// A command reaches its package's function with the player and the words; the store keeps
/// values as JSON across a reload, and its writes come out once.
#[test]
fn commands_and_the_store() {
    let dir = folder(
        "store",
        &[(
            "st",
            r#"
            nvf.command("note", { help = "keep a note" }, function(p, args)
              nvf.store.set("note:" .. p.character_id, { text = table.concat(args, " "), n = #args })
              p:tell("kept")
            end)
            nvf.on("load", function() local v = nvf.store.get("note:Ann-1") if v then nvf.log("note " .. v.text) end end)
            "#,
            "",
        )],
    );
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    assert_eq!(h.commands(), vec![("note".to_string(), false, "keep a note".to_string(), "st".to_string())]);
    h.set_view(one_player());
    h.emit(Event::Command { who: Some(who(7, "Ann")), package: "st".into(), name: "note".into(), args: vec!["buy".into(), "ammo".into()], line: "buy ammo".into() });
    h.tick(clock(1.0), 8.0);
    assert_eq!(h.take_store_writes(), vec![("st".to_string(), "note:Ann-1".to_string(), Some(r#"{"n":2,"text":"buy ammo"}"#.to_string()))]);
    assert!(h.take_store_writes().is_empty());
    h.take_log();
    h.reload("st").unwrap();
    assert!(h.take_log().iter().any(|l| l.text.contains("note buy ammo")));
}

/// A reload that fails keeps the old package running.
#[test]
fn a_failed_reload_keeps_the_old_one() {
    let dir = folder("reload", &[("r", r#"nvf.command("ping", function(p) p:tell("pong") end)"#, "")]);
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    std::fs::write(dir.join("r").join("main.luau"), "this is not lua").unwrap();
    assert!(h.reload("r").is_err());
    assert_eq!(h.commands().len(), 1);
    assert!(h.status()[0].on);
}

/// Timers: after runs once, every again, at a game hour once when the clock passes it.
#[test]
fn timers_run_when_due() {
    let dir = folder(
        "timers",
        &[(
            "t",
            r#"
            nvf.after(1, function() nvf.chat.broadcast("once") end)
            nvf.every(2, function() nvf.chat.broadcast("every") end)
            nvf.at(12, function() nvf.chat.broadcast("noon") end)
            "#,
            "permissions = [\"chat\"]",
        )],
    );
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    let said = |h: &mut Host| -> Vec<String> {
        h.take_actions().into_iter().filter_map(|(_, _, a)| if let Action::Broadcast { text, .. } = a { Some(text) } else { None }).collect()
    };
    h.tick(clock(0.5), 11.0);
    assert!(said(&mut h).is_empty());
    h.tick(clock(1.1), 11.5);
    assert_eq!(said(&mut h), vec!["once"]);
    h.tick(clock(2.1), 12.1);
    assert_eq!(said(&mut h), vec!["every", "noon"]);
    h.tick(clock(4.2), 12.5);
    assert_eq!(said(&mut h), vec!["every"]);
}

/// A handle on a player who left reads nil and asks for nothing.
#[test]
fn a_handle_on_a_player_who_left_is_stale() {
    let dir = folder("stale", &[("s", r#"local kept nvf.on("player_ready", function(p) kept = p end) nvf.command("poke", function() assert(kept.level == nil) assert(kept:tell("x") == nil) end)"#, "")]);
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    h.set_view(one_player());
    h.emit(Event::PlayerReady { who: who(7, "Ann") });
    h.tick(clock(1.0), 8.0);
    h.set_view(View::default());
    h.emit(Event::Command { who: None, package: "s".into(), name: "poke".into(), args: vec![], line: String::new() });
    h.tick(clock(2.0), 8.0);
    assert!(h.take_actions().is_empty());
    assert!(h.status()[0].errors == 0, "{:?}", h.take_log());
}

/// A window's button calls the function the window was shown with; quest rules come out.
#[test]
fn windows_and_quest_rules() {
    let dir = folder(
        "ui",
        &[(
            "w",
            r#"
            nvf.quests.rule("MyBunkerQuest", { cooldown = 3600, min_players = 2, message = "Back in {time}" })
            nvf.on("player_ready", function(p)
              p:window{ id = "vote", title = "Vote", list = { "Yes", "No" }, buttons = { "ok" }, on = function(p, b, sel) p:tell(b .. " " .. tostring(sel)) end }
            end)
            "#,
            "permissions = [\"quests\"]",
        )],
    );
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    assert_eq!(h.quest_rules()[0].min_players, 2);
    h.set_view(one_player());
    h.emit(Event::PlayerReady { who: who(7, "Ann") });
    h.tick(clock(1.0), 8.0);
    let w = h.take_actions();
    assert!(matches!(&w[0].2, Action::Window { window, .. } if window.list.len() == 2 && window.buttons == vec![("ok".to_string(), "ok".to_string())]));
    assert!(h.has_window("w", 7, "vote"));
    h.emit(Event::Ui { who: who(7, "Ann"), package: "w".into(), window: "vote".into(), button: "ok".into(), selected: Some(1), input: None });
    h.tick(clock(2.0), 8.0);
    assert_eq!(h.take_actions()[0].2, Action::Tell { session: 7, text: "ok 2".into() });
    assert!(!h.has_window("w", 7, "vote"));
}

/// The memory limit stops a package that grows without end (an error, not a crash).
#[test]
fn the_memory_limit_holds() {
    let dir = folder("mem", &[("m", r#"nvf.command("grow", function() local t = {} for i = 1, 1e8 do t[i] = string.rep("x", 1000) .. i end end)"#, "")]);
    let mut h = Host::new(&dir, Limits { memory: 8 << 20, call: Duration::from_secs(5), budget: Duration::from_secs(5), ..Limits::default() });
    h.load_all();
    h.emit(Event::Command { who: None, package: "m".into(), name: "grow".into(), args: vec![], line: String::new() });
    h.tick(clock(1.0), 8.0);
    let st = h.status();
    assert_eq!(st[0].errors + st[0].cuts, 1, "{:?}", h.take_log());
}

/// The examples in tools/online/server/scripts load, and do what their README says: /online shows
/// a window, the daily reward gives once a day, the arena refuses a hit inside it outside a
/// match and its terminal opens the queues.
#[test]
fn the_example_packages_load_and_work() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/online/server/scripts");
    let mut h = Host::new(&dir, Limits::default());
    assert_eq!(h.load_all(), ["arena", "bounty", "daily-reward", "online"].map(str::to_string), "{:?}", h.take_log());
    h.set_view(one_player());
    h.emit(Event::Command { who: Some(who(7, "Ann")), package: "online".into(), name: "online".into(), args: vec![], line: String::new() });
    h.emit(Event::Command { who: Some(who(7, "Ann")), package: "daily-reward".into(), name: "daily".into(), args: vec![], line: String::new() });
    h.emit(Event::Command { who: Some(who(7, "Ann")), package: "daily-reward".into(), name: "daily".into(), args: vec![], line: String::new() });
    h.tick(clock(1.0), 8.0);
    let acts: Vec<Action> = h.take_actions().into_iter().map(|a| a.2).collect();
    assert!(matches!(&acts[0], Action::Window { window, .. } if window.list.len() == 1 && window.list[0].starts_with("Ann, level 3")), "{acts:?}");
    let gives = acts.iter().filter(|a| matches!(a, Action::Give { .. })).count();
    assert_eq!(gives, 2, "caps and the item, once: {acts:?}");
    assert!(matches!(acts.last(), Some(Action::Notify { text, .. }) if text.starts_with("Your daily reward is ready again in")), "{acts:?}");
    // Outside the arena the server's own PvP rules stand; inside it only a match's
    // opponents hurt one another.
    let outside = h.hook(&Hook::CanDamage { attacker: who(7, "Ann"), victim: who(7, "Ann") });
    assert!(matches!(outside, Some(Answer::Allow(Ok(())))), "{outside:?}");
    assert!(h.take_store_writes().iter().any(|(p, k, _)| p == "daily-reward" && k == "last:Ann-1"));
    let mut v = one_player();
    v.players[0].cell = "MPArena".into();
    h.set_view(v);
    let refused = h.hook(&Hook::CanDamage { attacker: who(7, "Ann"), victim: who(7, "Ann") });
    assert!(matches!(refused, Some(Answer::Allow(Err(_)))), "{refused:?}");
    // Its terminal opens the queues.
    h.emit(Event::Activate { who: who(7, "Ann"), package: "arena".into(), reference: "MPArenaTerminal".into() });
    h.tick(clock(2.0), 8.0);
    let acts: Vec<Action> = h.take_actions().into_iter().map(|a| a.2).collect();
    assert!(acts.iter().any(|a| matches!(a, Action::Window { window, .. } if window.id == "arena-menu" && window.list.len() == 3)), "{acts:?}");
    assert_eq!(h.terminals(), vec![("MPArenaTerminal".to_string(), "arena".to_string())]);
}

/// A respawn rule takes places (a reference, a spot of a cell) and a wait; `nil` takes it
/// back.
#[test]
fn a_respawn_rule_names_its_places() {
    let dir = folder(
        "respawn-rule",
        &[(
            "rules",
            r#"
            nvf.on("player_ready", function(p)
              p:respawn_rule({ at = { "MarkerA", { cell = "Arena", x = 1, y = 2, z = 3, yaw = 90 } }, wait = 2, keep = true })
              p:respawn_rule(nil)
            end)
            "#,
            "permissions = [\"players.write\"]",
        )],
    );
    let mut h = Host::new(&dir, Limits::default());
    assert_eq!(h.load_all(), vec!["rules".to_string()]);
    h.set_view(one_player());
    h.emit(Event::PlayerReady { who: who(7, "Ann") });
    h.tick(clock(1.0), 8.0);
    let acts: Vec<Action> = h.take_actions().into_iter().map(|a| a.2).collect();
    let spot = Target::Spot { cell: "Arena".into(), pos: [1.0, 2.0, 3.0], yaw: 90f32.to_radians(), lean: [0.0; 2] };
    assert_eq!(acts, vec![Action::RespawnRule { session: 7, rule: Some(RespawnRule { at: vec![Target::Reference("MarkerA".into()), spot], wait: 2.0, keep: true }) }, Action::RespawnRule { session: 7, rule: None }]);
}

/// A character's variables, its with an NPC and its party's are apart from one another and
/// from the package's store, kept by character (not by session), and written to the
/// database as the store's rows; a party's do not come back from the database.
#[test]
fn scoped_variables() {
    let dir = folder(
        "vars",
        &[(
            "q",
            r#"
            nvf.command("go", { help = "go" }, function(p)
              local v = p:vars()
              v.hides = (v.hides or 0) + 1
              local m = p:vars("MPTraderBuster")
              m.met = true
              m.gone = 1
              m.gone = nil
              local g = p:party_vars()
              g.kills = { n = 2 }
              nvf.store.set("plain", 1)
              nvf.log("hides " .. v.hides .. " met " .. tostring(p:vars("mptraderbuster").met) .. " other " .. tostring(p:vars("Other").met)
                .. " kills " .. g.kills.n .. " names " .. table.concat(m(), ",") .. " count " .. #v
                .. " keys " .. table.concat(nvf.store.keys(), ","))
              local ok = pcall(function() nvf.store.set("\1p/ann-1/hides", 9) end)
              nvf.log("forged " .. tostring(ok) .. " " .. tostring(nvf.store.get("\1p/ann-1/hides")))
            end)
            "#,
            "",
        )],
    );
    let mut h = Host::new(&dir, Limits::default());
    h.load_store([("q".to_string(), "\u{1}p/ann-1/hides".to_string(), "4".to_string()), ("q".to_string(), "\u{1}g/3/old".to_string(), "1".to_string())]);
    h.load_all();
    h.set_view(one_player());
    h.emit(Event::Command { who: Some(who(7, "Ann")), package: "q".into(), name: "go".into(), args: vec![], line: String::new() });
    h.tick(clock(1.0), 8.0);
    let log: Vec<String> = h.take_log().into_iter().map(|l| l.text).collect();
    assert!(log.iter().any(|l| l.contains("hides 5 met true other nil kills 2 names met count 1 keys plain")), "{log:?}");
    assert!(log.iter().any(|l| l.contains("forged false nil")), "{log:?}");
    let mut writes = h.take_store_writes();
    writes.sort();
    let q = |k: &str, v: Option<&str>| ("q".to_string(), k.to_string(), v.map(str::to_string));
    assert_eq!(
        writes,
        vec![
            q("\u{1}g/3/old", None),
            q("\u{1}g/c:ann-1/kills", Some(r#"{"n":2}"#)),
            q("\u{1}n/ann-1/mptraderbuster/gone", None),
            q("\u{1}n/ann-1/mptraderbuster/met", Some("true")),
            q("\u{1}p/ann-1/hides", Some("5")),
            q("plain", Some("1")),
        ]
    );
}

/// A kept timer comes due by the real clock, a player's only while its character plays;
/// it is a row of the store until then and gone after; one taken away never runs.
#[test]
fn kept_timers() {
    let dir = folder(
        "kept-timers",
        &[(
            "t",
            r#"
            nvf.command("set", { help = "set" }, function(p)
              p:timer("daily", 10, { npc = "MPBuster" })
              p:timer("never", 10)
              p:timer("never", nil)
              nvf.timer("week", 20)
              nvf.log("left " .. math.floor(p:timer_left("daily")) .. " " .. tostring(p:timer_left("never")) .. " " .. math.floor(nvf.timer_left("week")))
            end)
            nvf.on("timer", function(p, name, data)
              nvf.log("due " .. name .. " for " .. (p and p.name or "the server") .. " with " .. tostring(data and data.npc))
            end)
            "#,
            "",
        )],
    );
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    h.set_view(one_player());
    h.emit(Event::Command { who: Some(who(7, "Ann")), package: "t".into(), name: "set".into(), args: vec![], line: String::new() });
    h.tick(clock(1.0), 8.0);
    let texts = |h: &mut Host| h.take_log().into_iter().map(|l| l.text).collect::<Vec<_>>();
    let log = texts(&mut h);
    assert!(log.iter().any(|l| l.contains("left 10 nil 20")), "{log:?}");
    let keys: Vec<String> = h.take_store_writes().into_iter().filter(|(_, _, v)| v.is_some()).map(|(_, k, _)| k).collect();
    assert_eq!(keys, vec!["\u{1}t/-/week".to_string(), "\u{1}t/ann-1/daily".to_string()]);
    // Not due yet.
    h.tick(clock(9.0), 8.0);
    h.tick(clock(10.0), 8.0);
    assert!(!texts(&mut h).iter().any(|l| l.contains("due ")));
    // The player's is due while it is away: it waits; the server's own runs without anyone.
    h.set_view(View::default());
    h.tick(clock(25.0), 8.0);
    h.tick(clock(25.1), 8.0);
    let log = texts(&mut h);
    assert!(log.iter().any(|l| l.contains("due week for the server with nil")), "{log:?}");
    assert!(!log.iter().any(|l| l.contains("due daily")), "{log:?}");
    // Back: it runs, once, and its row goes.
    h.set_view(one_player());
    h.tick(clock(27.0), 8.0);
    h.tick(clock(27.1), 8.0);
    let log = texts(&mut h);
    assert!(log.iter().any(|l| l.contains("due daily for Ann with MPBuster")), "{log:?}");
    h.tick(clock(29.0), 8.0);
    h.tick(clock(29.1), 8.0);
    assert!(!texts(&mut h).iter().any(|l| l.contains("due ")));
    let gone: Vec<String> = h.take_store_writes().into_iter().filter(|(_, _, v)| v.is_none()).map(|(_, k, _)| k).collect();
    assert_eq!(gone, vec!["\u{1}t/-/week".to_string(), "\u{1}t/ann-1/daily".to_string()]);
}

/// A topic's gate answers for a player and the actor spoken with (a failing gate says no,
/// a topic nobody gates is open), and a chosen topic reaches its listeners.
#[test]
fn a_topic_s_gate_and_its_listener() {
    let dir = folder(
        "topics",
        &[(
            "talk",
            r#"
            nvf.dialogue.gate("MPSmokesDone", function(p, npc) return p:count("Caps001") >= 40 and npc.edid == "MPBuster" end)
            nvf.dialogue.gate("MPBroken", function(p, npc) error("no") end)
            nvf.dialogue.on("mpsmokesdone", function(p, npc) p:tell("thanks from " .. npc.name) end)
            "#,
            "permissions = [\"quests\"]",
        )],
    );
    // A hook's 0.5 ms is cut now and then on a busy machine: this test is not about the cut.
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), ..Limits::default() });
    h.load_all();
    h.set_view(one_player());
    assert_eq!(h.dialogue_topics(), (vec!["mpbroken".to_string(), "mpsmokesdone".to_string()], vec!["mpsmokesdone".to_string()]));
    let buster = Victim { reference: 0x0A00_0001, base: 0x0A00_0002, edid: "MPBuster".into(), name: "Buster".into() };
    let other = Victim { edid: "MPOther".into(), ..buster.clone() };
    let open = h.gate("MPSmokesDone", &who(7, "Ann"), &buster);
    assert!(open, "{:?}", h.take_log());
    assert!(!h.gate("mpsmokesdone", &who(7, "Ann"), &other));
    assert!(!h.gate("MPBroken", &who(7, "Ann"), &buster));
    assert!(h.gate("MPNobody", &who(7, "Ann"), &buster));
    h.emit(Event::Dialogue { who: who(7, "Ann"), topic: "MPSmokesDone".into(), speaker: buster });
    h.tick(clock(1.0), 8.0);
    let acts: Vec<Action> = h.take_actions().into_iter().map(|(_, _, a)| a).collect();
    assert_eq!(acts, vec![Action::Tell { session: 7, text: "thanks from Buster".into() }]);
}

/// `from`'s files and folders in `to`, which is made.
fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.path().is_dir() {
            copy_folder(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// The shipped `quests` package turned on in a copy, as it is.
fn shipped_quests(test: &str) -> PathBuf {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/online/server/scripts/quests");
    let dir = std::env::temp_dir().join(format!("nvf-lua-test-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_folder(&from, &dir.join("quests"));
    let manifest = dir.join("quests/package.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    assert!(text.contains("enabled = false"), "the shipped package is off until its plugin is on the server");
    std::fs::write(manifest, text.replace("enabled = false", "enabled = true")).unwrap();
    dir
}

/// The shipped package ([`shipped_quests`]) with a job board of rows (`jobs-board.toml`) at
/// the terminal of its notice board, which is off here, and two quests of kills, as rows of
/// package.toml: the older layout.
fn quests_package(test: &str) -> PathBuf {
    let dir = shipped_quests(test);
    let p = dir.join("quests");
    std::fs::remove_dir_all(p.join("board")).unwrap();
    let manifest = std::fs::read_to_string(p.join("package.toml")).unwrap();
    let hunt = "\n[[config.quests]]\nid = \"test_hunt\"\nname = \"Coyote hunt\"\nkind = \"kill\"\nmatch = [\"coyote\"]\ncount = 6\nparty = true\nlevel = 2\noffer = \"MPTestHuntOffer\"\ndone = \"MPTestHuntDone\"\ncaps = 70\nxp = 120\ncooldown = 1800\n\n[[config.quests]]\nid = \"test_cull\"\nboard = \"jobs\"\nname = \"Ant cull\"\nkind = \"kill\"\nnames = [\"Giant Worker Ant\", \"Fire Ant Soldier\"]\ntarget_name = \"Giant Ant\"\ncount = 10\nlevel = 5\ncaps = 200\nxp = 220\ncooldown = 7200\n";
    std::fs::write(p.join("package.toml"), manifest + "\n" + include_str!("jobs-board.toml") + hunt).unwrap();
    dir
}

/// The actions asked, but the Pip-Boy's journal (sent every 2 s when it changed; its own
/// test, [`the_quests_are_in_the_pipboy`]). An exchange is made as the server makes it, and is
/// here as what it takes and pays each player; what its answer asks for follows.
fn acts(h: &mut Host) -> Vec<Action> {
    let mut out = Vec::new();
    loop {
        let mut made = false;
        for (package, id, a) in h.take_actions() {
            let Action::Exchange { shares, rows, why, .. } = a else {
                if !matches!(a, Action::Journal { .. }) {
                    out.push(a);
                }
                continue;
            };
            made = true;
            if !h.unchanged(&package, &rows) {
                h.done(&package, id, false, "what it writes has changed since it was asked");
                continue;
            }
            h.write_rows(&package, &rows);
            h.done(&package, id, true, "");
            for s in shares {
                let session = s.session;
                out.extend(s.take.into_iter().map(|(item, count)| Action::Take { session, item, count, why: why.clone() }));
                let caps: i32 = s.give.iter().filter(|g| g.0 == "Caps001").map(|g| g.1).sum();
                if s.xp > 0 || caps > 0 {
                    out.push(Action::Reward { session, xp: s.xp, caps: caps as u32 });
                }
                out.extend(s.give.into_iter().filter(|g| g.0 != "Caps001").map(|(item, count)| Action::Give { session, item, count, why: why.clone() }));
                out.extend(s.perks.into_iter().map(|perk| Action::Perk { session, perk }));
            }
        }
        if !made {
            return out;
        }
        h.tick(h.clock, h.last_hour.unwrap_or(8.0));
    }
}

/// An exchange (§26.298): asked as one action with the rows it writes, which are the store's
/// only once the server says so; its function hears the answer; the second of two on the same
/// variable is refused, so one job is paid once.
#[test]
fn an_exchange_is_made_once() {
    let dir = folder(
        "exchange",
        &[(
            "job",
            r#"
            nvf.on("player_ready", function(p) p:vars().job = "taken" end)
            nvf.on("chat", function(p)
              for i = 1, 2 do
                p:exchange({ why = "a job", take = { { "Scrap", 3 } }, give = { { item = "Stimpak" } }, caps = 20, xp = 50, clear = { "job" }, timers = { again = 60 } }, function(ok, why)
                  p:tell(i .. " " .. tostring(ok) .. " " .. why .. " " .. tostring(p:vars().job) .. " " .. tostring(p:timer_left("again")))
                end)
              end
              p:tell("asked " .. p:vars().job)
            end)
            "#,
            "permissions = [\"items\"]",
        )],
    );
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    h.set_view(one_player());
    h.emit(Event::PlayerReady { who: who(7, "Ann") });
    h.emit(Event::Chat { who: who(7, "Ann"), channel: "all".into(), text: "done".into() });
    h.tick(clock(1.0), 8.0);
    let tell = |text: &str| Action::Tell { session: 7, text: text.into() };
    let paid = [
        Action::Take { session: 7, item: "Scrap".into(), count: 3, why: "a job".into() },
        Action::Reward { session: 7, xp: 50, caps: 20 },
        Action::Give { session: 7, item: "Stimpak".into(), count: 1, why: "a job".into() },
    ];
    let a = acts(&mut h);
    assert_eq!(a[..3], paid, "{:?}", h.take_log());
    assert_eq!(a[3..], [tell("asked taken"), tell("1 true  nil 60"), tell("2 false what it writes has changed since it was asked nil 60")]);
}

/// The caps an exchange moves on accounts and in treasuries.
type Money = Vec<(Purse, i64)>;

/// The exchanges asked, made as the server makes them (the rows and the answers), as their
/// shares and their money; the other actions but the notices are left out.
fn exchanges(h: &mut Host) -> Vec<(Vec<Share>, Money)> {
    let mut out = Vec::new();
    for (package, id, a) in h.take_actions() {
        let Action::Exchange { shares, money, rows, .. } = a else { continue };
        if h.unchanged(&package, &rows) {
            h.write_rows(&package, &rows);
            h.done(&package, id, true, "");
            out.push((shares, money));
        } else {
            h.done(&package, id, false, "what it writes has changed since it was asked");
        }
    }
    out
}

/// Ann (7) plays, Bob (8) too when `bob`; the server knows both, and Cid (9), who is away.
fn a_few(bob: bool) -> View {
    let mut v = one_player();
    if bob {
        v.players.push(PlayerView { session: 8, slot: 2, id: 8, character: "bob-1".into(), name: "Bob".into(), ready: true, items: vec![("Caps001".into(), 1000)], ..Default::default() });
    }
    v.characters = std::sync::Arc::new(BTreeMap::from([(7, "Ann".to_string()), (8, "Bob".to_string()), (9, "Cid".to_string())]));
    v.balances = BTreeMap::from([(9, 300)]);
    v
}

/// Accounts and treasuries in an exchange (§26.298), below 0 out of them; only with the
/// permission; a gift waits for its character and comes to it once, with its words.
#[test]
fn caps_move_on_accounts_and_a_gift_waits() {
    let main = r#"
        nvf.on("chat", function(p, text)
          if text == "bank" then
            local cid = nvf.characters.get("cid")
            nvf.exchange({ { player = p, take = { { "Scrap", 1 } }, bank = -20 }, { account = cid.id, bank = nvf.bank.balance(cid.id) / 10 }, { faction = "Khans", treasury = -5 }, { store = { sum = 1 } } }, "a deal", function(ok) p:tell(tostring(ok) .. nvf.store.get("sum")) end)
          else
            nvf.gift(8, { give = { { "Stimpak", 2 } }, caps = 50, note = "From Ann" })
          end
        end)
    "#;
    let dir = folder("bank", &[("bank", main, "permissions = [\"items\", \"bank\"]"), ("poor", "local ok, why = pcall(nvf.bank.balance, 7) nvf.log(tostring(ok) .. tostring(why))", "")]);
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    assert!(h.permitted("bank"));
    assert!(h.take_log().iter().any(|l| l.text.contains("false") && l.text.contains("needs the permission")), "no accounts without the permission");
    h.set_view(a_few(false));
    let say = |text: &str| Event::Chat { who: who(7, "Ann"), channel: "all".into(), text: text.into() };
    h.emit(say("bank"));
    h.tick(clock(1.0), 8.0);
    let x = exchanges(&mut h);
    assert_eq!(x.len(), 1, "{:?}", h.take_log());
    assert_eq!(x[0].1, vec![(Purse::Account(7), -20), (Purse::Account(9), 30), (Purse::Faction("Khans".into()), -5)]);
    h.tick(clock(1.1), 8.0);
    assert_eq!(acts(&mut h), vec![Action::Tell { session: 7, text: "true1".into() }]);
    // Bob is away: nothing comes; then he plays, and it comes once.
    h.emit(say("gift"));
    h.tick(clock(3.0), 8.0);
    h.tick(clock(5.0), 8.0);
    assert!(exchanges(&mut h).is_empty());
    h.set_view(a_few(true));
    h.tick(clock(7.0), 8.0);
    let x = exchanges(&mut h);
    assert_eq!(x, vec![(vec![Share { session: 8, give: vec![("Stimpak".into(), 2), ("Caps001".into(), 50)], ..Default::default() }], vec![])], "{:?}", h.take_log());
    assert_eq!(acts(&mut h), vec![Action::Notify { session: 8, text: "From Ann".into() }]);
    h.tick(clock(200.0), 8.0);
    assert!(exchanges(&mut h).is_empty(), "once");
}

/// A package's zones are told to the server; who stands in one is read from the view; the
/// new events come with their arguments, and the travel hooks answer.
#[test]
fn zones_and_the_new_events_are_heard() {
    let dir = folder(
        "zones",
        &[(
            "zones",
            r#"
            nvf.zones.add("Gate", "point:gate 800")
            nvf.zones.add("yard", { cell = "Yard", x = 1, y = 2, z = 3, radius = 50 })
            nvf.on("zone_enter", function(p, id) p:tell(id .. #nvf.zones.players(id) .. tostring(p:in_zone(id)) .. tostring(p:in_zone("yard"))) end)
            nvf.on("death", function(p, k) p:tell("by " .. (k and k.name .. k.id or "nobody")) end)
            nvf.on("house_lost", function(p, house, why) nvf.log(p.name .. " " .. tostring(p.valid) .. house .. why) end)
            nvf.on("casino_win", function(p, b) p:tell(b.game .. b.stake .. " " .. b.won) end)
            nvf.hook("can_travel", function(p, from, to) if to == "Primm" then return false, "closed" end end)
            nvf.hook("travel_price", function(p, from, to, price) return price + 25 end)
            "#,
            "permissions = [\"hooks\"]",
        )],
    );
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    let zones: Vec<_> = h.zones().into_iter().map(|z| (z.1, z.2)).collect();
    assert_eq!(zones, vec![("gate".to_string(), ZoneAt::Named("point:gate 800".into())), ("yard".to_string(), ZoneAt::Sphere { cell: "Yard".into(), pos: [1.0, 2.0, 3.0], radius: 50.0 })], "{:?}", h.take_log());
    let mut v = a_few(true);
    v.zones.insert(("zones".into(), "gate".into()), vec![7]);
    h.set_view(v);
    let ann = who(7, "Ann");
    h.emit(Event::Zone { who: ann.clone(), package: "zones".into(), zone: "gate".into(), inside: true });
    h.emit(Event::Death { who: ann.clone(), killer: Some(who(8, "Bob")) });
    h.emit(Event::House { change: HouseChange::Lost, who: Who { session: 0, id: 9, character: String::new(), name: "Cid".into() }, house: "shack".into(), why: "unpaid".into() });
    h.emit(Event::Casino { who: ann.clone(), bet: Bet { game: "slots".into(), stake: 10, ..Default::default() }, won: Some(40) });
    h.tick(clock(1.0), 8.0);
    let told: Vec<String> = acts(&mut h).into_iter().filter_map(|a| match a { Action::Tell { text, .. } => Some(text), _ => None }).collect();
    assert_eq!(told, ["gate1truefalse", "by Bob8", "slots10 40"], "{:?}", h.take_log());
    let to = |to: &str| Hook::CanTravel { who: ann.clone(), from: "Goodsprings".into(), to: to.into() };
    assert_eq!(h.hook(&to("Primm")), Some(Answer::Allow(Err("closed".into()))));
    assert_eq!(h.hook(&to("Nipton")), Some(Answer::Allow(Ok(()))));
    assert_eq!(h.hook(&Hook::TravelPrice { who: ann.clone(), from: "A".into(), to: "B".into(), price: 0.0 }), Some(Answer::Number(25.0)));
}

/// The shipped bounty: Bob puts 1000 caps on Ann, 10% the server's; a kill in the arena pays
/// nothing, one outside pays the killer's account all of it, once; one that ran out goes back
/// to the account of who put it.
#[test]
fn a_bounty_is_paid_once_or_goes_back() {
    let mut h = Host::new(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/online/server/scripts"), Limits::default());
    h.load_all();
    h.set_view(a_few(true));
    let (ann, bob) = (who(7, "Ann"), who(8, "Bob"));
    let put = |w: &Who, line: &str| Event::Command { who: Some(w.clone()), package: "bounty".into(), name: "bounty".into(), args: line.split(' ').map(str::to_string).collect(), line: line.into() };
    h.emit(put(&bob, "Ann 1000"));
    h.tick(clock(1.0), 8.0);
    let x = exchanges(&mut h);
    assert_eq!(x.len(), 1, "{:?}", h.take_log());
    assert_eq!((&x[0].0[0].take, &x[0].1), (&vec![("Caps001".to_string(), 1000)], &vec![]));
    // In the arena: nothing.
    let mut v = a_few(true);
    v.players[0].cell = "MPArena".into();
    h.set_view(v);
    h.emit(Event::Death { who: ann.clone(), killer: Some(bob.clone()) });
    h.tick(clock(2.0), 8.0);
    assert!(exchanges(&mut h).is_empty());
    // Two deaths heard at once: paid once.
    h.set_view(a_few(true));
    h.emit(Event::Death { who: ann.clone(), killer: Some(bob.clone()) });
    h.emit(Event::Death { who: ann.clone(), killer: Some(bob.clone()) });
    h.tick(clock(3.0), 8.0);
    assert_eq!(exchanges(&mut h), vec![(vec![], vec![(Purse::Account(8), 900)])], "{:?}", h.take_log());
    h.tick(clock(4.0), 8.0);
    h.tick(clock(5.0), 8.0);
    assert!(exchanges(&mut h).is_empty(), "nothing is left on that head");
    // On Cid, who is away, from what Bob has; nobody earns it in a week.
    h.emit(put(&bob, "Cid 200"));
    h.tick(clock(6.0), 8.0);
    assert_eq!(exchanges(&mut h).len(), 1);
    h.tick(clock(100.0), 8.0);
    assert!(exchanges(&mut h).is_empty());
    h.tick(clock(8.0 * 86400.0), 8.0);
    assert_eq!(exchanges(&mut h), vec![(vec![], vec![(Purse::Account(8), 180)])], "{:?}", h.take_log());
}

/// The last journal the package sent player 7, if any since the last look.
fn journal_of(h: &mut Host) -> Option<Vec<JournalQuest>> {
    h.take_actions().into_iter().filter_map(|a| match a.2 {
        Action::Journal { session: 7, quests } => Some(quests),
        _ => None,
    }).next_back()
}

/// The player's quests go to its Pip-Boy (§26.218): the list once it is in the world (an
/// empty one at first), again only when it changes; a taken quest is running with its goal
/// and count, then "go back"; one turned in is completed while its cooldown runs. A
/// journal's state is checked by the host.
#[test]
fn the_quests_are_in_the_pipboy() {
    let dir = quests_package("pipboy");
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let ann = who(7, "Ann");
    let npc = Victim { reference: 0x0A00_0001, base: 0x0A00_0002, edid: "GSSunnySmiles".into(), name: "Sunny".into() };
    h.set_view(one_player());
    h.tick(clock(3.0), 8.0);
    assert_eq!(journal_of(&mut h), Some(vec![]), "{:?}", h.take_log());
    h.tick(clock(6.0), 8.0);
    assert_eq!(journal_of(&mut h), None, "nothing changed");
    h.emit(Event::Dialogue { who: ann.clone(), topic: "MPTestHuntOffer".into(), speaker: npc.clone() });
    h.tick(clock(9.0), 8.0);
    let j = journal_of(&mut h).expect("a journal once the quest is taken");
    let hunt = j.iter().find(|q| q.id == "test_hunt").expect("the hunt");
    assert_eq!((hunt.name.as_str(), hunt.state), ("Coyote hunt", JournalState::Running));
    assert_eq!(hunt.objectives, vec![("kill 6 x coyote (0 of 6)".to_string(), false)]);
    let coyote = Victim { reference: 0xFF00_0010, base: 0x0010_0001, edid: "VCrTier1CoyoteMed".into(), name: "Coyote".into() };
    h.emit(Event::Kill { killer: Some(ann.clone()), victim: coyote.clone() });
    h.tick(clock(12.0), 8.0);
    let j = journal_of(&mut h).unwrap();
    assert_eq!(j.iter().find(|q| q.id == "test_hunt").unwrap().objectives[0].0, "kill 6 x coyote (1 of 6)");
    for _ in 0..5 {
        h.emit(Event::Kill { killer: Some(ann.clone()), victim: coyote.clone() });
    }
    h.tick(clock(15.0), 8.0);
    let j = journal_of(&mut h).unwrap();
    assert_eq!(j.iter().find(|q| q.id == "test_hunt").unwrap().objectives, vec![("kill 6 x coyote (6 of 6)".to_string(), true), ("Go back for your reward".to_string(), false)]);
    h.emit(Event::Dialogue { who: ann.clone(), topic: "MPTestHuntDone".into(), speaker: npc.clone() });
    h.tick(clock(18.0), 8.0);
    // The hand-in is an exchange: done once the server says so.
    assert!(acts(&mut h).contains(&Action::Reward { session: 7, xp: 120, caps: 70 }));
    h.tick(clock(21.0), 8.0);
    let j = journal_of(&mut h).unwrap();
    let hunt = j.iter().find(|q| q.id == "test_hunt").unwrap();
    assert_eq!(hunt.state, JournalState::Completed);
    // A rejoin (ready again) is sent the list anew though nothing changed.
    h.emit(Event::PlayerReady { who: Who { character: "ann-1".into(), ..ann.clone() } });
    h.tick(clock(24.0), 8.0);
    assert!(journal_of(&mut h).is_some_and(|j| j.iter().any(|q| q.id == "test_hunt")));
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
    // The host checks what a script sends.
    let bad = folder("pipboy-bad", &[("j", "nvf.on('player_ready', function(p) p:journal({ { id = 'x', state = 'lost' } }) end)", "")]);
    let mut h = Host::new(&bad, Limits::default());
    assert_eq!(h.load_all(), vec!["j".to_string()]);
    h.set_view(one_player());
    h.emit(Event::PlayerReady { who: ann });
    h.tick(clock(1.0), 8.0);
    assert!(journal_of(&mut h).is_none());
    assert!(h.take_log().iter().any(|l| l.warn && l.text.contains("running, completed or failed")));
}

/// The quests of quest.luau, by the shipped rows and one of kills: a kill quest is offered by its topic only
/// to a character of its level, counts the kills of whatever its `match` is part of the
/// Editor ID of, pays at its `done` topic and waits its cooldown; a fetch quest takes its
/// items and can be taken again after its cooldown.
#[test]
fn the_quest_module_s_quests() {
    let dir = quests_package("quests");
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let ann = who(7, "Ann");
    let npc = Victim { reference: 0x0A00_0001, base: 0x0A00_0002, edid: "GSSunnySmiles".into(), name: "Sunny".into() };
    let mut v = one_player();
    v.players[0].level = 1;
    h.set_view(v.clone());
    // Level 1: the coyote hunt (level 2) is not offered; its `done` neither.
    assert!(!h.gate("MPTestHuntOffer", &ann, &npc), "{:?}", h.take_log());
    v.players[0].level = 3;
    h.set_view(v.clone());
    assert!(h.gate("MPTestHuntOffer", &ann, &npc), "{:?}", h.take_log());
    assert!(!h.gate("MPTestHuntDone", &ann, &npc));
    h.emit(Event::Dialogue { who: ann.clone(), topic: "MPTestHuntOffer".into(), speaker: npc.clone() });
    h.tick(clock(1.0), 8.0);
    assert!(acts(&mut h).contains(&Action::Notify { session: 7, text: "Quest taken: Coyote hunt".into() }), "{:?}", h.take_log());
    // Taken: not offered again; five kills of coyotes of any form and one of something else.
    assert!(!h.gate("MPTestHuntOffer", &ann, &npc));
    let coyote = Victim { reference: 0xFF00_0010, base: 0x0010_0001, edid: "VCrTier1CoyoteMed".into(), name: "Coyote".into() };
    for edid in ["VCrTier1CoyoteMed", "vspawntier1coyotesmall", "NVCrGecko", "VCrTier1CoyoteDenMother", "LvlCoyote", "VCrTier1CoyoteSmallNR"] {
        h.emit(Event::Kill { killer: Some(ann.clone()), victim: Victim { edid: edid.into(), ..coyote.clone() } });
    }
    h.tick(clock(2.0), 8.0);
    let a = acts(&mut h);
    assert_eq!(a.last(), Some(&Action::Notify { session: 7, text: "Coyote hunt: 5 of 6".into() }), "{a:?}");
    assert!(!h.gate("MPTestHuntDone", &ann, &npc));
    h.emit(Event::Kill { killer: Some(ann.clone()), victim: coyote.clone() });
    h.emit(Event::Kill { killer: Some(ann.clone()), victim: coyote });
    h.tick(clock(3.0), 8.0);
    assert_eq!(acts(&mut h), vec![Action::Notify { session: 7, text: "Coyote hunt: done, go back for your reward".into() }]);
    assert!(h.gate("MPTestHuntDone", &ann, &npc));
    h.emit(Event::Dialogue { who: ann.clone(), topic: "MPTestHuntDone".into(), speaker: npc.clone() });
    h.tick(clock(4.0), 8.0);
    let a = acts(&mut h);
    assert!(a.contains(&Action::Reward { session: 7, xp: 120, caps: 70 }), "{a:?}");
    // Its cooldown (half an hour) runs: neither topic is listed.
    assert!(!h.gate("MPTestHuntOffer", &ann, &npc) && !h.gate("MPTestHuntDone", &ann, &npc));

    // The fetch quest: its `done` is listed with the ten hides held; it takes them, pays,
    // and waits its hour.
    h.emit(Event::Dialogue { who: ann.clone(), topic: "MPQGeckoHidesOffer".into(), speaker: npc.clone() });
    h.tick(clock(5.0), 8.0);
    acts(&mut h);
    assert!(!h.gate("MPQGeckoHidesDone", &ann, &npc));
    v.players[0].items.push(("GeckoHide".into(), 9));
    h.set_view(v.clone());
    assert!(!h.gate("MPQGeckoHidesDone", &ann, &npc), "nine of ten");
    v.players[0].items.last_mut().unwrap().1 = 10;
    h.set_view(v);
    assert!(h.gate("MPQGeckoHidesDone", &ann, &npc));
    h.emit(Event::Dialogue { who: ann.clone(), topic: "MPQGeckoHidesDone".into(), speaker: npc.clone() });
    h.tick(clock(6.0), 8.0);
    let a = acts(&mut h);
    assert!(a.contains(&Action::Take { session: 7, item: "GeckoHide".into(), count: 10, why: "quest gecko_hides".into() }), "{a:?}");
    assert!(a.contains(&Action::Reward { session: 7, xp: 120, caps: 150 }), "{a:?}");
    assert!(!h.gate("MPQGeckoHidesOffer", &ann, &npc), "its cooldown runs");
    h.tick(clock(1700.0), 8.0);
    assert!(!h.gate("MPTestHuntOffer", &ann, &npc), "the hunt's half hour is not over");
    h.tick(clock(3700.0), 8.0);
    assert!(h.gate("MPQGeckoHidesOffer", &ann, &npc), "an hour later it is offered again: {:?}", h.take_log());
    assert!(h.gate("MPTestHuntOffer", &ann, &npc), "and the hunt");
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// Every shipped quest is paid for what is brought; a taken one tells how it goes as its
/// items come in and where to take them; its giver's status topic is listed once one of
/// the giver's quests is taken (a giver with no topic closes the conversation).
#[test]
fn the_shipped_quests_are_brought_not_killed() {
    let dir = quests_package("status");
    for f in std::fs::read_dir(dir.join("quests/quests/goodsprings")).unwrap() {
        assert!(std::fs::read_to_string(f.unwrap().path()).unwrap().contains("kind = \"fetch\""));
    }
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let ann = who(7, "Ann");
    let npc = Victim { reference: 0x0A00_0001, base: 0x0A00_0002, edid: "GSEasyPete".into(), name: "Pete".into() };
    let mut v = one_player();
    h.set_view(v.clone());
    assert!(!h.gate("MPQPeteStatus", &ann, &npc), "nothing taken yet: {:?}", h.take_log());
    h.emit(Event::Dialogue { who: ann.clone(), topic: "MPQMantisHuntOffer".into(), speaker: npc.clone() });
    h.tick(clock(1.0), 8.0);
    assert_eq!(acts(&mut h), vec![Action::Notify { session: 7, text: "Quest taken: Mantis forelegs".into() }]);
    assert!(h.gate("MPQPeteStatus", &ann, &npc));
    assert!(!h.gate("MPQSunnyStatus", &ann, &npc), "none of hers");
    // The first look notes what is held; two forelegs more are told of, and the last ones.
    h.tick(clock(6.0), 8.0);
    assert!(acts(&mut h).is_empty());
    v.players[0].items.push(("MantisLeg".into(), 2));
    h.set_view(v.clone());
    h.tick(clock(11.0), 8.0);
    assert_eq!(acts(&mut h), vec![Action::Notify { session: 7, text: "Mantis forelegs: 2 of 6".into() }]);
    h.emit(Event::Dialogue { who: ann.clone(), topic: "MPQPeteStatus".into(), speaker: npc.clone() });
    h.tick(clock(12.0), 8.0);
    assert!(acts(&mut h).contains(&Action::Notify { session: 7, text: "Mantis forelegs: 2 of 6".into() }));
    v.players[0].items.last_mut().unwrap().1 = 7;
    h.set_view(v);
    h.tick(clock(16.0), 8.0);
    assert_eq!(acts(&mut h), vec![Action::Notify { session: 7, text: "Mantis forelegs: you have it all, turn it in (Easy Pete)".into() }]);
    assert!(h.gate("MPQMantisHuntDone", &ann, &npc));
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// A farm of farm.luau, by the shipped row: taken at its board it spawns 6 to 8 tagged
/// animals of the taker's tier and moves the taker in; anyone else coming in is put out;
/// with no animal alive each taker is owed the tier's reward; once they have left the
/// animals go, the cell is reset and the farm rests; the reward is paid at the board. The
/// shipped farm is a worldspace (26.209): a player is in it in any of its cells.
#[test]
fn the_farm_module_s_farm() {
    let dir = quests_package("farm");
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    assert_eq!(h.terminals(), vec![("MPJobBoardGS".to_string(), "quests".to_string())]);
    let (ann, bob) = (who(7, "Ann"), who(8, "Bob"));
    let mut v = one_player();
    v.players[0].level = 9;
    v.players[0].cell = "GSTown".into();
    v.players.push(PlayerView { session: 8, slot: 2, character: "Bob-1".into(), name: "Bob".into(), account: "bob".into(), ready: true, level: 2, cell: "GSTown".into(), ..Default::default() });
    v.players[0].character = "Ann-1".into();
    h.set_view(v.clone());
    let press = |h: &mut Host, w: &Who, button: &str, t: f64| {
        // The farm is listed at the job board: its use opens the jobs, whose "farms"
        // button opens the farms (one window, not two).
        h.emit(Event::Activate { who: w.clone(), package: "quests".into(), reference: "MPJobBoardGS".into() });
        h.tick(clock(t - 0.2), 8.0);
        let shown = acts(h);
        assert!(matches!(shown.as_slice(), [Action::Window { window, .. }] if window.id == "jobs" && window.buttons.iter().any(|b| b.0 == "farms")), "{shown:?} {:?}", h.take_log());
        h.emit(Event::Ui { who: w.clone(), package: "quests".into(), window: "jobs".into(), button: "farms".into(), selected: None, input: None });
        h.tick(clock(t), 8.0);
        let shown = acts(h);
        assert!(shown.iter().any(|a| matches!(a, Action::Window { window, .. } if window.id == "farms" && window.list.len() == 1)), "{shown:?} {:?}", h.take_log());
        h.emit(Event::Ui { who: w.clone(), package: "quests".into(), window: "farms".into(), button: button.into(), selected: Some(0), input: None });
        h.tick(clock(t + 0.1), 8.0);
        acts(h)
    };
    // Ann (level 9: the level 8 tier) takes it.
    let a = press(&mut h, &ann, "take", 1.0);
    let spawned: Vec<&Action> = a.iter().filter(|x| matches!(x, Action::Spawn { .. })).collect();
    assert!((6..=8).contains(&spawned.len()), "{a:?} {:?}", h.take_log());
    let Action::Spawn { tag: Some(tag), form, count: 1, at: Target::Reference(at) } = spawned[0] else { panic!("{:?}", spawned[0]) };
    assert!(tag.starts_with("farm:ranch:") && ["VCrTier2GeckoMed", "VCrTier2GoldenGeckoSmall", "VCrTier1GiantMantisSmall", "VCrTier2GiantMantisMed"].contains(&form.as_str()) && at == "MPFarm02Spawn01", "{:?}", spawned[0]);
    // All of one pack: geckos and mantises would fight each other.
    let mantis = form.contains("Mantis");
    assert!(spawned.iter().all(|x| matches!(x, Action::Spawn { form, .. } if form.contains("Mantis") == mantis)), "{a:?}");
    assert!(a.contains(&Action::Teleport { session: 7, to: Target::Reference("MPFarm02Enter".into()) }), "{a:?}");
    // The server made them: the host keeps them under the tag, and counts those alive.
    let refs: Vec<u32> = (0..spawned.len() as u32).map(|i| 0xFF00_0100 + i).collect();
    h.spawned("quests", tag, &refs);
    assert_eq!(h.spawns(), vec![("quests".to_string(), tag.clone(), refs.clone())]);
    v.players[0].cell = "MPFarm02 1,4".into();
    v.tagged.insert(("quests".into(), tag.clone()), refs.len() as u32);
    h.set_view(v.clone());
    // Bob cannot take it, and is put out when he walks in.
    let a = press(&mut h, &bob, "take", 3.0);
    assert_eq!(a, vec![Action::Notify { session: 8, text: "This farm is taken by Ann".into() }]);
    h.emit(Event::CellEnter { who: bob.clone(), cell: "MPFarm02 1,4".into(), from: "GSTown".into() });
    h.emit(Event::CellEnter { who: ann.clone(), cell: "MPFarm02 1,5".into(), from: "MPFarm02 1,4".into() });
    h.tick(clock(5.0), 8.0);
    let a = acts(&mut h);
    assert_eq!(a, vec![Action::Teleport { session: 8, to: Target::Reference("MPFarm02Exit".into()) }, Action::Notify { session: 8, text: "This place is closed: someone else is clearing it".into() }]);
    // One of its animals killed carries the tag in the kill.
    assert_eq!(h.run("quests", "local t = nil nvf.on('kill', function(k, v) nvf.log('tag ' .. tostring(v.tag)) end) return 1").as_deref(), Ok("1"));
    h.emit(Event::Kill { killer: Some(ann.clone()), victim: Victim { reference: refs[0], base: 1, edid: "NVCrGoldenGecko".into(), name: "Gecko".into() } });
    h.tick(clock(7.0), 8.0);
    assert!(h.take_log().iter().any(|l| l.text.ends_with(&format!("tag {tag}"))));
    // None alive: cleared, Ann is owed the tier's reward.
    v.tagged.insert(("quests".into(), tag.clone()), 0);
    h.set_view(v.clone());
    h.tick(clock(9.5), 8.0);
    let a = acts(&mut h);
    assert_eq!(a, vec![Action::Notify { session: 7, text: "Danger Ranch is cleared. Loot what you like, then go back for your reward (250 caps, 400 XP).".into() }], "{:?}", h.take_log());
    // She leaves: a little later the animals go, the cell is reset and the farm rests.
    v.players[0].cell = "GSTown".into();
    h.set_view(v.clone());
    h.tick(clock(12.0), 8.0);
    assert!(acts(&mut h).is_empty());
    h.tick(clock(24.5), 8.0);
    let a = acts(&mut h);
    assert_eq!(a, vec![Action::Despawn { tag: tag.clone() }, Action::ResetCell { cell: "MPFarm02".into() }], "{:?}", h.take_log());
    assert_eq!(h.take_spawns("quests", tag), refs);
    assert!(h.spawns().is_empty());
    let a = press(&mut h, &bob, "take", 26.0);
    assert!(matches!(a.as_slice(), [Action::Notify { session: 8, text }] if text.starts_with("This farm is resting: free in ")), "{a:?}");
    // The reward is paid once, at the board; her own cooldown holds her from another farm.
    let a = press(&mut h, &ann, "collect", 28.0);
    assert_eq!(a, vec![Action::Reward { session: 7, xp: 400, caps: 250 }, Action::Notify { session: 7, text: "Reward for Danger Ranch: 250 caps, 400 XP".into() }]);
    let a = press(&mut h, &ann, "collect", 30.0);
    assert_eq!(a, vec![Action::Notify { session: 7, text: "Nobody owes you a farm's reward".into() }]);
    // Rested (300 s), Bob takes it; Ann is still held by her hour.
    let a = press(&mut h, &ann, "take", 400.0);
    assert!(matches!(a.as_slice(), [Action::Notify { session: 7, text }] if text.starts_with("You can take a farm again in ")), "{a:?}");
    let a = press(&mut h, &bob, "take", 402.0);
    assert!(a.iter().any(|x| matches!(x, Action::Spawn { form, .. } if ["VCrTier1GeckoSmall", "VCrTier1CoyoteSmall", "VCrTier1CoyoteMed"].contains(&form.as_str()))), "{a:?}");
    // The time limit with animals alive: lost, nothing owed, Bob (inside) is put out.
    let Some(Action::Spawn { tag: Some(tag2), .. }) = a.iter().find(|x| matches!(x, Action::Spawn { .. })) else { panic!() };
    h.spawned("quests", tag2, &[0xFF00_0200]);
    v.players[1].cell = "MPFarm02 2,3".into();
    v.tagged.insert(("quests".into(), tag2.clone()), 1);
    h.set_view(v);
    h.tick(clock(410.0), 8.0);
    assert!(acts(&mut h).is_empty(), "{:?}", h.take_log());
    h.tick(clock(402.0 + 1801.0), 8.0);
    let a = acts(&mut h);
    assert_eq!(a, vec![Action::Notify { session: 8, text: "Danger Ranch: time is up, the farm is lost".into() }, Action::Teleport { session: 8, to: Target::Reference("MPFarm02Exit".into()) }, Action::Despawn { tag: tag2.clone() }, Action::ResetCell { cell: "MPFarm02".into() }], "{:?}", h.take_log());
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// The shipped jobs of the board: `/jobs` lists them with what each asks and pays; one is
/// taken there, turned in with its items held (they are taken, the reward given once), and
/// then waits its cooldown; a cull counts kills by the creature's shown name, whatever its
/// base (a queen is not one of its names); a job above the character's level cannot be taken.
#[test]
fn the_board_s_repeatable_jobs() {
    let dir = quests_package("jobs");
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let ann = who(7, "Ann");
    let mut v = one_player();
    v.players[0].level = 5;
    h.set_view(v.clone());
    let t = Cell::new(0.0);
    let board = |h: &mut Host, button: &str, line: Option<u32>| -> (Vec<String>, Vec<Action>) {
        t.set(t.get() + 1.0);
        h.emit(Event::Activate { who: who(7, "Ann"), package: "quests".into(), reference: "MPJobBoardGS".into() });
        h.tick(clock(t.get()), 8.0);
        let shown = acts(h);
        let [Action::Window { window, .. }] = shown.as_slice() else { panic!("{shown:?} {:?}", h.take_log()) };
        let list = window.list.clone();
        if button.is_empty() {
            return (list, Vec::new());
        }
        h.emit(Event::Ui { who: who(7, "Ann"), package: "quests".into(), window: "jobs".into(), button: button.into(), selected: line, input: None });
        h.tick(clock(t.get() + 0.5), 8.0);
        // The press opens the board again; what the items' watch tells is not the press's.
        let (windows, rest): (Vec<_>, Vec<_>) = acts(h).into_iter().partition(|a| matches!(a, Action::Window { .. }));
        assert!(matches!(windows.as_slice(), [Action::Window { window, .. }] if window.id == "jobs"), "{windows:?}");
        (list, rest.into_iter().filter(|a| !matches!(a, Action::Notify { text, .. } if text.starts_with("Coyote hides: "))).collect())
    };
    let (list, _) = board(&mut h, "", None);
    assert_eq!(list.len(), 11, "{list:?}");
    assert_eq!(list[0], "Coyote hides: 8 x hide (120 caps, 80 XP)");
    assert_eq!(list[5], "Ant meat: 8 x piece (200 caps, 220 XP)");
    assert_eq!(list[10], "Ant cull: kill 10 x Giant Ant (200 caps, 220 XP)");
    // A line fits the board's window (about 62 letters of it).
    v.players[0].level = 50;
    h.set_view(v.clone());
    let (all, _) = board(&mut h, "", None);
    assert!(all.iter().all(|l| l.chars().count() <= 62), "{all:?}");
    v.players[0].level = 5;
    h.set_view(v.clone());
    // Level 5: the fire geckos' job (level 12) is listed as closed, and is not given.
    assert_eq!(list[2], "[not for you yet] Fire gecko hides: You need level 12");
    assert_eq!(board(&mut h, "take", Some(2)).1, vec![Action::Notify { session: 7, text: "You need level 12".into() }]);
    assert_eq!(board(&mut h, "take", None).1, vec![Action::Notify { session: 7, text: "Pick a line first".into() }]);
    // The hides: taken, not turned in without them, turned in with them, then waiting.
    assert_eq!(board(&mut h, "take", Some(0)).1, vec![Action::Notify { session: 7, text: "Quest taken: Coyote hides".into() }]);
    v.players[0].items.push(("NVCoyoteHide".into(), 4));
    h.set_view(v.clone());
    let (list, a) = board(&mut h, "finish", Some(0));
    assert_eq!(list[0], "[taken, 4 of 8] Coyote hides: 8 x hide");
    assert_eq!(a, vec![Action::Notify { session: 7, text: "The quest's goal is not met yet".into() }]);
    v.players[0].items.last_mut().unwrap().1 = 12;
    h.set_view(v.clone());
    let (list, a) = board(&mut h, "finish", Some(0));
    assert_eq!(list[0], "[turn it in] Coyote hides (120 caps, 80 XP)");
    assert_eq!(a[..2], [Action::Take { session: 7, item: "NVCoyoteHide".into(), count: 8, why: "quest coyote_hides".into() }, Action::Reward { session: 7, xp: 80, caps: 120 }], "{a:?}");
    let (list, a) = board(&mut h, "take", Some(0));
    assert!(list[0].starts_with("[again in ") && list[0].ends_with("] Coyote hides"), "{list:?}");
    assert!(matches!(a.as_slice(), [Action::Notify { text, .. }] if text.starts_with("You can take this quest again in ")), "{a:?}");
    // The cull: any base whose shown name is one of its names counts; a queen does not.
    assert_eq!(board(&mut h, "take", Some(10)).1, vec![Action::Notify { session: 7, text: "Quest taken: Ant cull".into() }]);
    for (edid, name) in [("VCrTier1AntWorkerMedNR", "Giant Worker Ant"), ("MS04CrAnt2Soldier", "Fire Ant Soldier"), ("CrAnt3Queen", "Giant Ant Queen")] {
        h.emit(Event::Kill { killer: Some(ann.clone()), victim: Victim { reference: 0xFF00_0001, base: 2, edid: edid.into(), name: name.into() } });
    }
    h.tick(clock(60.0), 8.0);
    assert_eq!(acts(&mut h).last(), Some(&Action::Notify { session: 7, text: "Ant cull: 2 of 10".into() }));
    let (list, a) = board(&mut h, "drop", Some(10));
    assert_eq!(list[10], "[taken, 2 of 10] Ant cull: kill 10 x Giant Ant");
    assert_eq!(a, vec![Action::Notify { session: 7, text: "Quest dropped: Ant cull".into() }]);
    // An hour later the hides are asked for again.
    h.tick(clock(3700.0), 8.0);
    t.set(3700.0);
    let (list, _) = board(&mut h, "", None);
    assert_eq!(list[0], "Coyote hides: 8 x hide (120 caps, 80 XP)");
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// The notice board's rules (board.luau) on a small board of the test's own: the manifest
/// put in place of the shipped one.
const NOTICE: &str = r#"
enabled = true
permissions = ["items", "quests", "world.write", "players.write"]
[config]
lang = "en"
[config.notice]
terminal = "MPBoard"
cooldown = 3600
parcel = "Parcel"
reach = 250
units_per_km = 70000
recipients = [
  { ref = "NearRef", name = "Near", place = "Town" },
  { ref = "FarRef", name = "Far", place = "Camp" },
  { ref = "GoneRef", name = "Gone", place = "Camp" },
]
courier = [
  { level = 1, name = "Easy", from = 0, to = 35000, grace = 120, pace = 100, caps = 50, caps_km = 100, xp = 40, xp_km = 100 },
  { level = 8, name = "Hard", from = 35000, grace = 60, pace = 200, caps = 100, caps_km = 200, xp = 80, xp_km = 200 },
]
meat = [{ item = "MeatA", name = "gecko meat", count = 3, caps = 60, xp = 50 }, { item = "MeatB", name = "claw meat", count = 2, caps = 600, xp = 500 }, { item = "MeatC", name = "ant meat", count = 5, caps = 90, xp = 70 }]
hide = [{ item = "HideA", name = "gecko hide", count = 4, caps = 80, xp = 60 }]
rare = [{ item = "RareA", name = "Stealth Boy", caps = 300, xp = 200 }]
[config.notice.warehouse]
limit = 1200
rest = 60
party = 4
offline = 300
kinds = [{ name = "Ammunition", loot = ["ware-ammo-1", "ware-ammo-2"] }, { name = "Medicine", loot = ["ware-meds-1", "ware-meds-2"] }]
tiers = [
  { level = 1, name = "Easy", packs = [["GangerA"]], animals = { min = 4, max = 4 }, caps = 100, xp = 150 },
  { level = 8, name = "Hard", packs = [["RaiderA"]], animals = { min = 6, max = 6 }, caps = 300, xp = 450 },
]
places = [{ id = "ware1", name = "Warehouse", cell = "MPWare01", enter = "MPWare01Enter", spawns = ["MPWare01Spawn01", "MPWare01Spawn02"], loot = "MPWare01Loot", doors = ["MPWare01Exit01"] }]
"#;

/// A board in play: the host, the view and the clock.
struct Board {
    h: Host,
    v: View,
    t: f64,
}

impl Board {
    fn new(test: &str) -> Board {
        let dir = quests_package(test);
        std::fs::write(dir.join("quests/package.toml"), NOTICE).unwrap();
        std::fs::remove_dir_all(dir.join("quests/farms")).unwrap();
        Board::with(&dir)
    }
    fn with(dir: &Path) -> Board {
        let mut h = Host::new(dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
        assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
        assert_eq!(h.terminals(), vec![("MPBoard".to_string(), "quests".to_string()), ("MPWare01Exit01".to_string(), "quests".to_string())]);
        let mut v = one_player();
        v.players[0].character = "Ann-1".into();
        v.players[0].cell = "Mojave -17,0".into();
        v.players[0].space = 1;
        v.players[0].pos = [10.0, 20.0, 30.0];
        let at = |name: &str, space: u32, there: bool| Some(RefView { name: name.into(), cell: format!("Cell{space}"), space, there, pos: [1000.0, 0.0, 0.0], ..Default::default() });
        v.refs.insert("nearref".into(), at("Near", 5, true));
        v.refs.insert("farref".into(), at("Far", 6, true));
        v.refs.insert("goneref".into(), at("Gone", 7, false));
        v.refs.insert("mpware01enter".into(), at("", 9, true));
        for (r, d) in [("nearref", 14_000.0), ("farref", 140_000.0), ("goneref", 7_000.0)] {
            v.ways.insert(("mpboard".into(), r.into()), Some(d));
        }
        let mut b = Board { h, v, t: 0.0 };
        b.step(2.0);
        b
    }
    fn step(&mut self, secs: f64) -> Vec<Action> {
        self.t += secs;
        self.h.set_view(self.v.clone());
        self.h.tick(clock(self.t), 8.0);
        acts(&mut self.h)
    }
    /// The board used: its window's words and lines.
    fn open(&mut self, w: &Who) -> (String, Vec<String>) {
        self.h.emit(Event::Activate { who: w.clone(), package: "quests".into(), reference: "MPBoard".into() });
        let a = self.step(0.1);
        let shown = a.iter().find_map(|a| match a {
            Action::Window { window, .. } if window.id == "board" => Some((window.text.clone(), window.list.clone())),
            _ => None,
        });
        shown.unwrap_or_else(|| panic!("{a:?} {:?}", self.h.take_log()))
    }
    fn press(&mut self, w: &Who, window: &str, button: &str, line: Option<u32>) -> Vec<Action> {
        self.h.emit(Event::Ui { who: w.clone(), package: "quests".into(), window: window.into(), button: button.into(), selected: line, input: None });
        self.step(0.1)
    }
    fn hold(&mut self, item: &str, n: i32) {
        let items = &mut self.v.players[0].items;
        items.retain(|i| i.0 != item);
        items.push((item.into(), n));
    }
}

fn notices(a: &[Action]) -> Vec<String> {
    a.iter().filter_map(|a| match a { Action::Notify { text, .. } => Some(text.clone()), _ => None }).collect()
}

/// One job at a time, and taking any holds the whole board for an hour, finished or given
/// up alike; the creature asked for is the same for everyone in an hour and another in the
/// next, and a job taken keeps what it asked.
#[test]
fn the_notice_board_gives_one_job_an_hour() {
    let mut b = Board::new("notice");
    let ann = who(7, "Ann");
    let (text, list) = b.open(&ann);
    assert!(text.contains("1 h 0 min"), "{text}");
    assert_eq!(list.len(), 5);
    assert_eq!(list[..2], ["Courier: a parcel, by a time", "Clear a warehouse"]);
    assert_eq!(list[3..], ["Hide: 4 x gecko hide (80 caps, 60 XP)", "Rare item: 1 x Stealth Boy (300 caps, 200 XP)"]);
    let rows = [("gecko meat", "MeatA", 3, 60, 50), ("claw meat", "MeatB", 2, 600, 500), ("ant meat", "MeatC", 5, 90, 70)];
    let asked = |list: &[String]| *rows.iter().find(|r| list[2].contains(r.0)).unwrap();
    let (name, item, count, caps, xp) = asked(&list);
    // Nothing to turn in; a line must be picked.
    assert_eq!(notices(&b.press(&ann, "board", "finish", None)), ["You have no job to turn in"]);
    assert_eq!(notices(&b.press(&ann, "board", "take", None)), ["Pick a line first"]);
    assert_eq!(notices(&b.press(&ann, "board", "take", Some(2))), [format!("Job taken: Meat: {name}")]);
    // Every other line is shut while it lasts.
    for line in [0, 1, 2, 3, 4] {
        assert_eq!(notices(&b.press(&ann, "board", "take", Some(line))), ["You have a job already: finish it or give it up"]);
    }
    // The hours turn: the board asks for another creature each, the job stays as it was.
    let mut last = list[2].clone();
    for _ in 0..7 {
        b.step(3600.0);
        let (text, now) = b.open(&ann);
        assert_ne!(now[2], last);
        assert!(text.contains(&format!("Bring {count} x {name} (0 of {count})")), "{text}");
        last = now[2].clone();
    }
    assert!(notices(&b.press(&ann, "board", "finish", None))[0].starts_with("Not enough yet"));
    b.hold(item, count);
    assert!(notices(&b.step(2.0)).iter().any(|n| n.ends_with("turn it in at the notice board")));
    let a = b.press(&ann, "board", "finish", None);
    assert!(a.contains(&Action::Take { session: 7, item: item.into(), count, why: "board: meat".into() }), "{a:?}");
    assert!(a.contains(&Action::Reward { session: 7, xp, caps }), "{a:?}");
    // The hour ran out long ago: another at once; given up, the board stays shut its hour.
    assert_eq!(notices(&b.press(&ann, "board", "take", Some(4))), ["Job taken: Rare item: Stealth Boy"]);
    assert_eq!(notices(&b.press(&ann, "board", "drop", None)), ["Job given up: Rare item: Stealth Boy"]);
    assert_eq!(notices(&b.press(&ann, "board", "take", Some(3))), ["The board has work for you again in 1 h 0 min"]);
    b.step(3601.0);
    b.step(1.0);
    assert_eq!(notices(&b.press(&ann, "board", "take", Some(3))), ["Job taken: Hide: gecko hide"]);
    let log = b.h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// The courier: an order a difficulty by the way to its NPC, the hard one from its level
/// on; the farther pays more; handed over by coming up to the NPC with the parcel; lost with
/// it, and failed when its time is over.
#[test]
fn the_courier_brings_a_parcel_in_time() {
    let mut b = Board::new("courier");
    let ann = who(7, "Ann");
    let lines = |b: &mut Board| {
        let a = b.press(&ann, "board", "take", Some(0));
        a.iter().find_map(|a| match a { Action::Window { window, .. } if window.id == "board_courier" => Some(window.list.clone()), _ => None }).unwrap_or_else(|| panic!("{a:?}"))
    };
    b.open(&ann);
    // The one who is not there is never the order's.
    assert_eq!(lines(&mut b), ["Easy: Near, Town, 0.2 km, 5 min, 70 caps", "[level 8] Hard"]);
    assert_eq!(notices(&b.press(&ann, "board_courier", "take", Some(1))), ["You need level 8"]);
    b.v.players[0].level = 8;
    b.open(&ann);
    assert_eq!(lines(&mut b)[1], "Hard: Far, Camp, 2.0 km, 13 min, 500 caps");
    let a = b.press(&ann, "board_courier", "take", Some(1));
    assert!(a.contains(&Action::Give { session: 7, item: "Parcel".into(), count: 1, why: "board: a parcel for FarRef".into() }), "{a:?}");
    b.hold("Parcel", 1);
    assert!(b.step(2.0).is_empty());
    // She dies: it lies with her things; she fetches it, and comes up to the NPC.
    b.hold("Parcel", 0);
    assert_eq!(notices(&b.step(2.0)), ["You do not have the parcel: if you died it is with your things"]);
    b.v.players[0].space = 6;
    b.v.players[0].pos = [900.0, 0.0, 0.0];
    assert!(b.step(2.0).is_empty(), "no parcel, no pay");
    b.hold("Parcel", 1);
    let a = b.step(2.0);
    assert!(a.contains(&Action::Take { session: 7, item: "Parcel".into(), count: 1, why: "board: a parcel for FarRef".into() }) && a.contains(&Action::Reward { session: 7, xp: 480, caps: 500 }), "{a:?}");
    b.hold("Parcel", 0);
    assert!(b.step(2.0).is_empty(), "paid once");
    // The next one is late: the parcel is taken back, nothing is paid.
    b.step(3600.0);
    b.step(1.0);
    b.open(&ann);
    lines(&mut b);
    b.press(&ann, "board_courier", "take", Some(0));
    b.hold("Parcel", 1);
    b.step(2.0);
    assert_eq!(notices(&b.step(245.0)), ["53 s left for the parcel to Near"]);
    let a = b.step(60.0);
    assert_eq!(a, vec![Action::Take { session: 7, item: "Parcel".into(), count: 1, why: "board: the parcel is taken back".into() }, Action::Notify { session: 7, text: "Too late: the parcel for Near is not wanted any more".into() }]);
    let log = b.h.take_log();
    assert!(log.iter().all(|l| !l.warn), "{log:?}");
}

/// A warehouse: its kind and difficulty chosen, the taker is moved in among the
/// difficulty's enemies and that kind's loot, is paid as it is cleared and comes out where it
/// stood; no other of the board's jobs may be taken meanwhile, nor for the hour.
#[test]
fn a_warehouse_is_cleared_for_its_loot() {
    let mut b = Board::new("ware");
    let ann = who(7, "Ann");
    b.v.players[0].level = 9;
    b.open(&ann);
    b.press(&ann, "board", "take", Some(1));
    let a = b.press(&ann, "board_ware", "choose", Some(1));
    let Some(Action::Window { window, .. }) = a.first() else { panic!("{a:?}") };
    assert_eq!((window.title.as_str(), window.list.clone()), ("Medicine", vec!["Easy: 4-4 enemies, 100 caps, 150 XP".to_string(), "Hard: 6-6 enemies, 300 caps, 450 XP".to_string()]));
    let a = b.press(&ann, "board_ware_tier", "take", Some(1));
    assert!(a.contains(&Action::Fill { containers: "MPWare01Loot".into(), preset: "ware-meds-2".into(), cell: None }), "{a:?}");
    assert!(a.contains(&Action::Teleport { session: 7, to: Target::Reference("MPWare01Enter".into()) }));
    let tags: Vec<String> = a.iter().filter_map(|x| match x { Action::Spawn { form, tag: Some(t), .. } if form == "RaiderA" => Some(t.clone()), _ => None }).collect();
    assert_eq!(tags.len(), 6, "{a:?}");
    let refs: Vec<u32> = (0..6).map(|i| 0xFF00_0100 + i).collect();
    b.h.spawned("quests", &tags[0], &refs);
    b.v.tagged.insert(("quests".into(), tags[0].clone()), 6);
    b.v.players[0].cell = "MPWare01".into();
    b.v.players[0].space = 9;
    b.step(3.0);
    let (text, _) = b.open(&ann);
    assert!(text.contains("its door takes you out"), "{text}");
    assert_eq!(notices(&b.press(&ann, "board", "take", Some(3))), ["You have a job already: finish it or give it up"]);
    // What lay there before goes first; the enemies are of this run.
    let at = |f: &dyn Fn(&Action) -> bool| a.iter().position(f).unwrap();
    assert!(at(&|x| matches!(x, Action::ResetCell { cell } if cell == "MPWare01")) < at(&|x| matches!(x, Action::Spawn { .. })));
    // The door before it is cleared asks first; "Stay" changes nothing.
    let door = |b: &mut Board| {
        b.h.emit(Event::Activate { who: ann.clone(), package: "quests".into(), reference: "MPWare01Exit01".into() });
        b.step(0.1)
    };
    let shut = door(&mut b);
    assert!(matches!(shut.as_slice(), [Action::Window { window, .. }] if window.id == "farm_door"), "{shut:?}");
    let stay = b.press(&ann, "farm_door", "stay", None);
    assert!(!stay.iter().any(|x| matches!(x, Action::Teleport { .. })), "{stay:?}");
    b.v.tagged.insert(("quests".into(), tags[0].clone()), 0);
    let a = b.step(3.0);
    assert!(a.contains(&Action::Reward { session: 7, xp: 450, caps: 300 }), "{a:?}");
    // Cleared: the door takes the player out at once.
    let a = door(&mut b);
    assert!(a.contains(&Action::Teleport { session: 7, to: Target::Spot { cell: "Mojave".into(), pos: [10.0, 20.0, 30.0], yaw: 0.0, lean: [0.0; 2] } }), "{a:?}");
    b.v.players[0].cell = "Mojave -17,0".into();
    let a = b.step(3.0);
    assert!(a.contains(&Action::Despawn { tag: tags[0].clone() }) && a.contains(&Action::ResetCell { cell: "MPWare01".into() }), "{a:?}");
    assert!(notices(&b.press(&ann, "board", "take", Some(3)))[0].starts_with("The board has work for you again in "));
    // Without the plugin's place the line says so and gives nothing.
    b.v.refs.insert("mpware01enter".into(), None);
    b.step(3700.0);
    b.step(1.0);
    assert_eq!(b.open(&ann).1[1], "Clear a warehouse: none open yet");
    assert_eq!(notices(&b.press(&ann, "board", "take", Some(1))), ["Clear a warehouse: none open yet"]);
    let log = b.h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// The board as shipped: its section loads in both languages, every form it names of a
/// warehouse's loot is a preset of the shipped loot file, and every line fits the window
/// (about 62 letters), at whatever hour, for each recipient at its farthest.
#[test]
fn the_shipped_notice_board_fits_its_window() {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/online/server");
    let part = |name: &str| std::fs::read_to_string(from.join(format!("scripts/quests/board/{name}.toml"))).unwrap().parse::<toml::Table>().unwrap();
    let (warehouses, courier) = (part("warehouses"), part("courier"));
    let presets = std::fs::read_to_string(from.join("economy/loot.toml")).unwrap();
    for kind in warehouses["kinds"].as_array().unwrap() {
        for preset in kind["loot"].as_array().unwrap() {
            assert!(presets.contains(&format!("\n[{}]\n", preset.as_str().unwrap())), "{preset}");
        }
    }
    for lang in ["en", "ru"] {
        let dir = shipped_quests(&format!("shipped-{lang}"));
        for (file, was, is) in [("package.toml", "lang = \"en\"", format!("lang = \"{lang}\"")), ("board/board.toml", "terminal = \"MPJobBoardGS\"", "terminal = \"MPBoard\"".into())] {
            let file = dir.join("quests").join(file);
            let text = std::fs::read_to_string(&file).unwrap();
            assert!(text.contains(was));
            std::fs::write(&file, text.replace(was, &is)).unwrap();
        }
        let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
        assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
        let mut b = Board { h, v: one_player(), t: 0.0 };
        b.v.players[0].character = "Ann-1".into();
        b.v.players[0].level = 50;
        b.v.refs.insert("mpware01enter".into(), Some(RefView { there: true, ..Default::default() }));
        for to in courier["recipients"].as_array().unwrap() {
            let r = to["ref"].as_str().unwrap().to_lowercase();
            b.v.refs.insert(r.clone(), Some(RefView { there: true, ..Default::default() }));
        }
        b.step(1.0);
        let ann = who(7, "Ann");
        let mut wide: Vec<String> = Vec::new();
        for to in courier["recipients"].as_array().unwrap() {
            // One recipient at a time, in the last difficulty's range.
            b.v.ways.clear();
            b.v.ways.insert(("mpboard".into(), to["ref"].as_str().unwrap().to_lowercase()), Some(180_000.0));
            b.step(3600.0);
            wide.extend(b.open(&ann).1);
            let a = b.press(&ann, "board", "take", Some(0));
            let Some(Action::Window { window, .. }) = a.first() else { panic!("{a:?}") };
            assert!(window.list[2].contains("2.6"), "{:?}", window.list);
            wide.extend(window.list.clone());
        }
        b.open(&ann);
        for (id, button, line) in [("board", "take", 1), ("board_ware", "choose", 0)] {
            let a = b.press(&ann, id, button, Some(line));
            let Some(Action::Window { window, .. }) = a.first() else { panic!("{a:?}") };
            wide.extend(window.list.clone());
        }
        wide.retain(|l| l.chars().count() > 62);
        wide.sort();
        wide.dedup();
        assert!(wide.is_empty(), "{lang}: {wide:#?}");
    }
}

/// The `quests` package's folders (§26.255): a file a quest, in folders of any name; what
/// each file's row says; a file that cannot be read, a second one of the same id and a draft
/// are left out with the others loaded; a quest written in Lua lies among them; a quest
/// taken out of the server is forgotten by who had it.
#[test]
fn quests_are_a_file_each() {
    let dir = shipped_quests("files");
    let p = dir.join("quests");
    let put = |name: &str, text: &str| {
        std::fs::create_dir_all(p.join(name).parent().unwrap()).unwrap();
        std::fs::write(p.join(name), text).unwrap();
    };
    put("npcs/doc.toml", "key = \"doc\"\nnpc = \"DocMitchell\"\n[name]\nen = \"Doc\"\nru = \"Док\"\n");
    put("quests/town/word.toml", "id = \"word\"\nkind = \"talk\"\ngiver = \"pete\"\nreceiver = \"doc\"\noffer = \"MPE_word_Offer\"\nto = \"MPE_word_To\"\ncaps = 5\nitems = [[\"Stimpak\", 2]]\nafter = \"\"\n[name]\nen = \"\"\nru = \"Весточка\"\n");
    put("quests/town/letter.toml", "id = \"letter\"\nkind = \"deliver\"\ngiver = \"pete\"\nreceiver = \"doc\"\nitem = \"Letter\"\ncount = 1\nafter = \"word\"\noffer = \"MPE_letter_Offer\"\ndone = \"MPE_letter_Done\"\n[name]\nen = \"A letter\"\n");
    put("quests/draft.toml", "id = \"draft\"\noff = true\nkind = \"talk\"\n");
    put("quests/broken.toml", "id = \"broken\"\nkind = \n");
    put("quests/noitem.toml", "id = \"noitem\"\nkind = \"fetch\"\n");
    put("quests/again/word.toml", "id = \"letter\"\nkind = \"talk\"\nto = \"X\"\n");
    put("quests/_old/gone.toml", "nonsense");
    put("quests/town/night.luau", "require(\"lib/quest\").define({ id = \"night\", kind = \"kill\", match = \"coyote\", offer = \"MPNightOffer\" })");
    put("retired.toml", "ids = [\"gone\", \"letter\"]\n");
    let limits = Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() };
    let mut h = Host::new(&dir, limits);
    h.load_store([("quests".to_string(), "\u{1}p/ann-1/q.gone".to_string(), "\"done\"".to_string())]);
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let warned: Vec<String> = h.take_log().into_iter().filter(|l| l.warn).map(|l| l.text).collect();
    // `again/word.toml` is read first (folders in name order) and has the id `letter`.
    assert_eq!(warned.len(), 3, "{warned:#?}");
    assert!(warned.iter().any(|w| w.contains("quests/broken.toml is left out")), "{warned:#?}");
    assert!(warned.iter().any(|w| w.contains("the quest noitem is left out") && w.contains("names its item")), "{warned:#?}");
    assert!(warned.iter().any(|w| w.contains("quests/town/letter.toml is left out: the quest letter is in quests/again/word.toml")), "{warned:#?}");
    std::fs::remove_dir_all(p.join("quests/again")).unwrap();
    h.reload("quests").unwrap();
    h.take_log();

    let ann = Who { character: "Ann-1".into(), ..who(7, "Ann") };
    let npc = Victim { reference: 1, base: 2, edid: "X".into(), name: "X".into() };
    let mut v = one_player();
    v.players[0].character = "Ann-1".into();
    h.set_view(v);
    let say = |h: &mut Host, topic: &str, t: f64| {
        h.emit(Event::Dialogue { who: ann.clone(), topic: topic.into(), speaker: npc.clone() });
        h.tick(clock(t), 8.0);
        acts(h)
    };
    assert!(h.gate("MPNightOffer", &ann, &npc), "the quest written in Lua");
    assert!(!h.gate("MPE_letter_Offer", &ann, &npc), "comes after the word");
    assert!(h.gate("MPE_word_Offer", &ann, &npc) && !h.gate("MPE_word_To", &ann, &npc));
    // Its English name is empty: the Russian one stands in.
    assert_eq!(say(&mut h, "MPE_word_Offer", 1.0), vec![Action::Notify { session: 7, text: "Quest taken: Весточка".into() }]);
    h.tick(clock(4.0), 8.0);
    let j = journal_of(&mut h).unwrap();
    assert_eq!(j.iter().find(|q| q.id == "word").unwrap().objectives[0].0, "talk to Doc (0 of 1)");
    assert!(h.gate("MPE_word_To", &ann, &npc));
    let a = say(&mut h, "MPE_word_To", 5.0);
    assert!(a.contains(&Action::Reward { session: 7, xp: 0, caps: 5 }), "{a:?}");
    assert!(a.contains(&Action::Give { session: 7, item: "Stimpak".into(), count: 2, why: "quest word".into() }), "{a:?}");
    assert!(h.gate("MPE_letter_Offer", &ann, &npc));
    let a = say(&mut h, "MPE_letter_Offer", 5.5);
    h.tick(clock(9.0), 8.0);
    let j = journal_of(&mut h).unwrap_or_else(|| panic!("{a:?} {:?}", h.take_log()));
    assert_eq!(j.iter().find(|q| q.id == "letter").unwrap().text, "Turned in at: Doc");
    // A retired quest is forgotten as its character comes in; one that is back is kept.
    h.emit(Event::PlayerReady { who: ann.clone() });
    h.tick(clock(12.0), 8.0);
    let log = h.take_log();
    assert_eq!(log.iter().filter(|l| l.text.contains("no longer on this server")).map(|l| l.text.contains("quest gone ")).collect::<Vec<_>>(), vec![true], "{log:?}");
    assert!(!log.iter().any(|l| l.warn && !l.text.contains("left out")), "{log:?}");
}

/// A server that keeps the older package.toml, all rows in one file, runs as it did: its
/// farm and its board go before the files of the same names, its quests give way to theirs.
#[test]
fn the_older_package_toml_still_works() {
    let dir = shipped_quests("older");
    let manifest = std::fs::read_to_string(dir.join("quests/package.toml")).unwrap();
    let farm = std::fs::read_to_string(dir.join("quests/farms/ranch.toml")).unwrap().replace("\"MPFarm02\"", "\"MPOwnFarm\"");
    let own = "\n[config.givers.pete]\nname = \"Old Pete\"\ntopic = \"MPQPeteStatus\"\n[[config.quests]]\nid = \"gecko_hides\"\ngiver = \"pete\"\nkind = \"talk\"\nto = \"MPNowhere\"\n[config.notice]\nterminal = \"MPOwnBoard\"\n[[config.farms]]\n";
    std::fs::write(dir.join("quests/package.toml"), manifest + own + &farm).unwrap();
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
    assert!(log.iter().any(|l| l.text.contains("the farm ranch is read from package.toml, not from farms/ranch.toml")), "{log:?}");
    assert!(log.iter().any(|l| l.text.contains("the quest gecko_hides is read from quests/goodsprings/gecko_hides.toml")), "{log:?}");
    assert_eq!(h.terminals().into_iter().map(|t| t.0).collect::<Vec<_>>(), ["MPJobBoardGS", "MPOwnBoard"], "the farm's and the board's");
}

/// `nvf.toml` and `nvf.files` read the package's own folder and nothing outside it.
#[test]
fn a_package_reads_its_own_data_only() {
    let main = r#"
local function refused(f, ...) local ok = pcall(f, ...); return not ok end
assert(nvf.toml("none") == nil)
assert(nvf.toml("data/one").n == 1)
assert(refused(nvf.toml, "../other/package") and refused(nvf.toml, "/etc/passwd") and refused(nvf.toml, "data/one.toml") and refused(nvf.toml, "c:/x") and refused(nvf.toml, ""))
assert(refused(nvf.toml, "data/bad"))
assert(refused(nvf.files, "..") and refused(nvf.files, "data/../.."))
assert(#nvf.files("nowhere") == 0)
assert(table.concat(nvf.files("data"), " ") == "bad one sub/two", table.concat(nvf.files("data"), " "))
nvf.log("all read")
"#;
    let dir = folder("own-data", &[("a", main, ""), ("other", "", "")]);
    for (name, text) in [("one.toml", "\u{feff}n = 1"), ("bad.toml", "n ="), ("sub/two.toml", ""), ("_no.toml", ""), ("read me.toml", ""), ("notes.txt", "")] {
        let f = dir.join("a/data").join(name);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    }
    let mut h = Host::new(&dir, Limits::default());
    h.load_all();
    let log = h.take_log();
    assert!(log.iter().any(|l| l.text.contains("all read")), "{log:?}");
    assert!(log.iter().any(|l| l.warn && l.text.contains("data/read me is passed over")), "{log:?}");
}

/// An NPC of the editor's own (§26.269) by lib/people.luau: put at its point once the server
/// starts, back after its death, moved with its point, left alone by a reload, gone with its
/// file.
#[test]
fn an_npc_of_the_editors_own_stands_at_its_point() {
    let dir = shipped_quests("people");
    let p = dir.join("quests");
    let point = |x: f32| std::fs::write(p.join("points/camp.toml"), format!("id = 'camp'\ncell = 'WastelandNV'\nx = {x:.1}\ny = 0.0\nz = 5.0\nyaw = 90.0\n")).unwrap();
    std::fs::create_dir_all(p.join("points")).unwrap();
    point(1000.0);
    let npc = p.join("npcs/own_ivan.toml");
    std::fs::write(&npc, "key = 'own_ivan'\nnpc = 'MPE_own_ivan'\nplugin = 'OnlineQuests.esp'\n[name]\nen = 'Ivan'\n[body]\npoint = 'camp'\nmortal = true\nrespawn = 60\n[body.like]\nplugin = 'FalloutNV.esm'\nform = 5\n").unwrap();
    std::fs::write(p.join("npcs/own_idle.toml"), "key = 'own_idle'\nnpc = 'MPE_own_idle'\n[body]\nmortal = true\n").unwrap();
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let tag = "npc:own_ivan".to_string();
    let puts = |x: f32| vec![Action::Despawn { tag: tag.clone() }, Action::Spawn { form: "MPE_own_ivan".into(), count: 1, at: Target::Spot { cell: "WastelandNV".into(), pos: [x, 0.0, 5.0], yaw: 90f32.to_radians(), lean: [0.0; 2] }, tag: Some(tag.clone()) }, Action::Manner { tag: tag.clone(), manner: Manner { keeps: true, ..Default::default() } }];
    let mut v = one_player();
    let see = |h: &mut Host, v: &mut View, n: u32| {
        v.tagged.insert(("quests".into(), tag.clone()), n);
        h.set_view(v.clone());
    };
    // What the server does with the actions: the tag's references kept, or dropped.
    let serve = |h: &mut Host| {
        let done = acts(h);
        for a in &done {
            match a {
                Action::Despawn { tag } => drop(h.take_spawns("quests", tag)),
                Action::Spawn { tag: Some(tag), .. } => h.spawned("quests", tag, &[0xFF00_0001]),
                _ => {}
            }
        }
        done
    };
    // One of the last run is there: a start makes it anew, once. One with no point is not put.
    h.spawned("quests", &tag, &[0xFF00_0000]);
    see(&mut h, &mut v, 1);
    h.emit(Event::ServerStart);
    h.tick(clock(1.0), 8.0);
    h.tick(clock(3.0), 8.0);
    assert_eq!(serve(&mut h), puts(1000.0), "{:?}", h.take_log());
    h.tick(clock(5.0), 8.0);
    assert_eq!(serve(&mut h), vec![]);
    // Killed: back a minute later.
    see(&mut h, &mut v, 0);
    h.tick(clock(10.0), 8.0);
    h.tick(clock(60.0), 8.0);
    assert_eq!(serve(&mut h), vec![]);
    h.tick(clock(75.0), 8.0);
    assert_eq!(serve(&mut h), puts(1000.0));
    see(&mut h, &mut v, 1);
    // Read again: it stays; and goes along with its point.
    h.reload("quests").unwrap();
    h.tick(clock(80.0), 8.0);
    h.tick(clock(82.0), 8.0);
    assert_eq!(serve(&mut h), puts(1000.0)[2..], "{:?}", h.take_log());
    // Its level, health, route and things (§26.280): told with no new body.
    std::fs::write(p.join("points/well.toml"), "id = 'well'\ncell = 'WastelandNV'\nx = 1500.0\ny = 0.0\nz = 5.0\n").unwrap();
    let plain = std::fs::read_to_string(&npc).unwrap();
    std::fs::write(&npc, plain.replace("respawn = 60\n", "respawn = 60\nlevel = 12\nhealth = 400\nloot = true\nroute = ['well', 'gone']\nwait = 20\n")).unwrap();
    h.reload("quests").unwrap();
    h.tick(clock(82.5), 8.0);
    h.tick(clock(83.5), 8.0);
    let spot = |x: f32, yaw: f32| Target::Spot { cell: "WastelandNV".into(), pos: [x, 0.0, 5.0], yaw: yaw.to_radians(), lean: [0.0; 2] };
    let manner = Manner { level: Some(12), health: Some(400.0), keeps: false, route: vec![spot(1000.0, 90.0), spot(1500.0, 0.0)], wait: 20.0 };
    assert_eq!(serve(&mut h), vec![Action::Manner { tag: tag.clone(), manner }]);
    assert!(h.take_log().iter().any(|l| l.warn && l.text.contains("no point gone of its route")));
    std::fs::write(&npc, plain).unwrap();
    point(2000.0);
    h.reload("quests").unwrap();
    h.tick(clock(84.0), 8.0);
    h.tick(clock(86.0), 8.0);
    let ids: Vec<(u64, Action)> = h.take_actions().into_iter().map(|(_, id, a)| (id, a)).filter(|(_, a)| !matches!(a, Action::Journal { .. })).collect();
    assert_eq!(ids.iter().map(|a| a.1.clone()).collect::<Vec<_>>(), puts(2000.0));
    // Not in the plugin the server runs: told once, and not tried again.
    h.take_log();
    assert_eq!(h.take_spawns("quests", &tag), [0xFF00_0001]);
    h.done("quests", ids[1].0, false, "no form \"MPE_own_ivan\"");
    h.tick(clock(90.0), 8.0);
    h.tick(clock(300.0), 8.0);
    assert_eq!(serve(&mut h), vec![]);
    assert_eq!(h.take_log().iter().filter(|l| l.warn && l.text.contains("after the server's next restart")).count(), 1);
    // Its file gone, so is it.
    std::fs::remove_file(&npc).unwrap();
    h.reload("quests").unwrap();
    h.tick(clock(302.0), 8.0);
    h.tick(clock(304.0), 8.0);
    assert_eq!(serve(&mut h), vec![Action::Despawn { tag: tag.clone() }]);
}

/// A container of the editor's (§26.295) by lib/chests.luau: put at its point and filled, left
/// alone by a reload and a restart, filled at once by another preset, moved with its point,
/// put back when something takes it away, gone with its file.
#[test]
fn a_container_of_the_editor_s_stands_at_its_point_and_is_stocked() {
    let dir = shipped_quests("chests");
    let p = dir.join("quests");
    let point = |x: f32| std::fs::write(p.join("points/yard.toml"), format!("id = 'yard'\ncell = 'WastelandNV'\nx = {x:.1}\ny = 0.0\nz = 5.0\nyaw = 90.0\n")).unwrap();
    std::fs::create_dir_all(p.join("points")).unwrap();
    std::fs::create_dir_all(p.join("chests")).unwrap();
    point(1000.0);
    let file = p.join("chests/crate.toml");
    let chest = |loot: &str, refill: u32| std::fs::write(&file, format!("name = 'Crate'\npoint = 'yard'\nloot = '{loot}'\nrefill = {refill}\n[like]\nedid = 'FakeCrate'\nplugin = 'Fake.esm'\nform = 9\n")).unwrap();
    chest("food", 30);
    std::fs::write(p.join("chests/nowhere.toml"), "point = 'gone'\n[like]\nedid = 'FakeCrate'\n").unwrap();
    let limits = || Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() };
    let mut h = Host::new(&dir, limits());
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    assert!(h.take_log().iter().any(|l| l.warn && l.text.contains("nowhere stands nowhere")));
    let tag = "chest:crate".to_string();
    let stock = |loot: &str, minutes: u32, fresh: bool| Action::Stock { tag: tag.clone(), preset: loot.into(), minutes, fresh };
    let puts = |x: f32, loot: &str| {
        let at = Target::Spot { cell: "WastelandNV".into(), pos: [x, 0.0, 5.0], yaw: 90f32.to_radians(), lean: [0.0; 2] };
        let mut a = vec![Action::Despawn { tag: tag.clone() }, Action::Spawn { form: "FakeCrate".into(), count: 1, at, tag: Some(tag.clone()) }];
        a.extend((!loot.is_empty()).then(|| stock(loot, 30, true)));
        a
    };
    let mut v = one_player();
    let see = |h: &mut Host, v: &mut View, n: u32| {
        v.tagged.insert(("quests".into(), tag.clone()), n);
        h.set_view(v.clone());
    };
    let serve = |h: &mut Host| {
        let done: Vec<(u64, Action)> = h.take_actions().into_iter().map(|(_, id, a)| (id, a)).filter(|(_, a)| !matches!(a, Action::Journal { .. })).collect();
        for (_, a) in &done {
            match a {
                Action::Despawn { tag } => drop(h.take_spawns("quests", tag)),
                Action::Spawn { tag: Some(tag), .. } => h.spawned("quests", tag, &[0xFF00_0001]),
                _ => {}
            }
        }
        done
    };
    let acts = |h: &mut Host| serve(h).into_iter().map(|a| a.1).collect::<Vec<_>>();
    h.set_view(v.clone());
    h.emit(Event::ServerStart);
    h.tick(clock(1.0), 8.0);
    h.tick(clock(3.0), 8.0);
    assert_eq!(acts(&mut h), puts(1000.0, "food"), "{:?}", h.take_log());
    see(&mut h, &mut v, 1);
    h.tick(clock(5.0), 8.0);
    assert_eq!(acts(&mut h), vec![]);
    // The server starts again: it is there, and what is in it stays.
    let rows: Vec<(String, String, String)> = h.store_values("quests").into_iter().map(|(k, v)| ("quests".to_string(), k, v)).collect();
    let mut h = Host::new(&dir, limits());
    h.load_store(rows);
    h.load_all();
    see(&mut h, &mut v, 1);
    h.emit(Event::ServerStart);
    h.tick(clock(1.0), 8.0);
    h.tick(clock(3.0), 8.0);
    assert_eq!(acts(&mut h), vec![stock("food", 30, false)], "{:?}", h.take_log());
    // Another preset, or other minutes: no new container.
    for (loot, minutes, fresh, at) in [("ammo", 30, true, 5.0), ("ammo", 90, false, 8.0), ("ammo", 30, false, 11.0)] {
        chest(loot, minutes);
        h.reload("quests").unwrap();
        h.tick(clock(at), 8.0);
        h.tick(clock(at + 2.0), 8.0);
        assert_eq!(acts(&mut h), vec![stock(loot, minutes, fresh)], "{:?}", h.take_log());
    }
    // No preset any more: anew, as the game has such a one.
    chest("", 30);
    h.reload("quests").unwrap();
    h.tick(clock(14.0), 8.0);
    h.tick(clock(16.0), 8.0);
    assert_eq!(acts(&mut h), puts(1000.0, ""));
    // Its point moved.
    chest("ammo", 30);
    point(2000.0);
    h.reload("quests").unwrap();
    h.tick(clock(17.0), 8.0);
    h.tick(clock(19.0), 8.0);
    let done = serve(&mut h);
    assert_eq!(done.iter().map(|a| a.1.clone()).collect::<Vec<_>>(), puts(2000.0, "ammo"));
    // Taken away by something else: back after a few seconds.
    see(&mut h, &mut v, 0);
    h.tick(clock(21.0), 8.0);
    h.tick(clock(23.0), 8.0);
    assert_eq!(acts(&mut h), vec![]);
    h.tick(clock(28.0), 8.0);
    let done = serve(&mut h);
    assert_eq!(done.iter().map(|a| a.1.clone()).collect::<Vec<_>>(), puts(2000.0, "ammo"));
    // Not in the server's plugins: told once, and not tried again.
    h.done("quests", done[1].0, false, "no form \"FakeCrate\"");
    h.take_spawns("quests", &tag);
    h.tick(clock(40.0), 8.0);
    h.tick(clock(80.0), 8.0);
    assert_eq!(acts(&mut h), vec![]);
    assert_eq!(h.take_log().iter().filter(|l| l.warn && l.text.contains("is not put in the world")).count(), 1);
    // Its file gone, so is it.
    std::fs::remove_file(&file).unwrap();
    h.reload("quests").unwrap();
    h.tick(clock(82.0), 8.0);
    h.tick(clock(84.0), 8.0);
    assert_eq!(acts(&mut h), vec![Action::Despawn { tag: tag.clone() }]);
}

/// An item of the editor's own (§26.310): a quest that gives it waits until the server's data
/// have it, and players read its name, not its Editor ID.
#[test]
fn a_quest_with_an_item_of_the_editor_s_waits_for_the_restart() {
    let dir = shipped_quests("items");
    let p = dir.join("quests");
    std::fs::create_dir_all(p.join("items")).unwrap();
    std::fs::write(p.join("items/old_key.toml"), "id = 'old_key'\nquest = true\n[name]\nen = 'Old key'\nru = 'Старый ключ'\n").unwrap();
    std::fs::write(p.join("quests/find.toml"), "id = 'find'\nkind = 'kill'\nmatch = ['gecko']\ncount = 1\noffer = 'MPFindOffer'\ndone = 'MPFindDone'\nitems = [['MPEItem_old_key', 1]]\n[name]\nen = 'Find'\n").unwrap();
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let ann = Who { character: "ann-1".into(), ..who(7, "Ann") };
    let sunny = Victim { reference: 0x0A00_0001, base: 0x0A00_0002, edid: "GSSunnySmiles".into(), name: "Sunny".into() };
    let mut v = one_player();
    // Published, and the server has not been restarted: not offered, and told of once.
    v.items = std::sync::Arc::new(["stimpak".to_string()].into());
    h.set_view(v.clone());
    h.tick(clock(1.0), 8.0);
    assert!(!h.gate("MPFindOffer", &ann, &sunny));
    assert!(!h.gate("MPFindOffer", &ann, &sunny));
    assert_eq!(h.take_log().iter().filter(|l| l.text.contains("waits for the server's restart: MPEItem_old_key")).count(), 1);
    // The next start has it.
    v.items = std::sync::Arc::new(["stimpak".to_string(), "mpeitem_old_key".to_string()].into());
    h.set_view(v.clone());
    assert!(h.gate("MPFindOffer", &ann, &sunny), "{:?}", h.take_log());
    h.emit(Event::Dialogue { who: ann.clone(), topic: "MPFindOffer".into(), speaker: sunny.clone() });
    h.tick(clock(2.0), 8.0);
    assert!(acts(&mut h).contains(&Action::Notify { session: 7, text: "Quest taken: Find".into() }), "{:?}", h.take_log());
    h.emit(Event::Kill { killer: Some(ann.clone()), victim: Victim { reference: 0x0A00_0005, base: 0x0A00_0006, edid: "CrGecko".into(), name: "Gecko".into() } });
    h.tick(clock(3.0), 8.0);
    acts(&mut h);
    h.emit(Event::Dialogue { who: ann.clone(), topic: "MPFindDone".into(), speaker: sunny });
    h.tick(clock(4.0), 8.0);
    let a = acts(&mut h);
    assert!(a.contains(&Action::Notify { session: 7, text: "Reward: Old key".into() }), "{a:?} {:?}", h.take_log());
}

/// A quest drawn as nodes (§26.266) by lib/graph.luau: talked through before it is taken,
/// answers by their conditions, the goals at marked points, another NPC, and the ending.
#[test]
fn a_quest_of_nodes_goes_from_step_to_step() {
    let dir = shipped_quests("graph");
    let p = dir.join("quests");
    std::fs::create_dir_all(p.join("points")).unwrap();
    std::fs::write(p.join("points/camp.toml"), "id = 'camp'\nname = 'Camp'\ncell = 'WastelandNV'\nx = 1000.0\ny = 0.0\nz = 0.0\n").unwrap();
    std::fs::write(p.join("quests/drawn.toml"), include_str!("graph-quest.toml")).unwrap();
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let ann = who(7, "Ann");
    let ann = Who { character: "ann-1".into(), ..ann };
    let sunny = Victim { reference: 0x0A00_0001, base: 0x0A00_0002, edid: "GSSunnySmiles".into(), name: "Sunny".into() };
    let pete = Victim { reference: 0x0A00_0003, base: 0x0A00_0004, edid: "GSEasyPete".into(), name: "Pete".into() };
    let mut v = one_player();
    v.players[0].place = "WastelandNV".into();
    v.players[0].pos = [9000.0, 0.0, 0.0];
    v.players[0].values.insert("speech".into(), 20.0);
    h.set_view(v.clone());
    let topics = ["T0", "T1", "T2", "T3", "T4", "T5"];
    let listed = |h: &mut Host, npc: &Victim| -> Vec<&'static str> { topics.into_iter().filter(|t| h.gate(t, &ann, npc)).collect() };
    let mut now = 1.0;
    let mut say = |h: &mut Host, npc: &Victim, topic: &str| {
        now += 0.2;
        h.emit(Event::Dialogue { who: ann.clone(), topic: topic.into(), speaker: npc.clone() });
        h.tick(clock(now), 8.0);
        (acts(h), now)
    };
    h.tick(clock(1.0), 8.0);
    // Only what opens the talk; then its answers, the one of the skill left out.
    assert_eq!(listed(&mut h, &sunny), ["T0"], "{:?}", h.take_log());
    say(&mut h, &sunny, "T0");
    assert_eq!(listed(&mut h, &sunny), ["T1"]);
    // On to the next node of hers: still not taken, and a new conversation begins anew.
    let (a, at) = say(&mut h, &sunny, "T1");
    assert_eq!(a, vec![]);
    assert_eq!(listed(&mut h, &sunny), ["T3"]);
    h.tick(clock(at + 5.0), 8.0);
    assert_eq!(listed(&mut h, &sunny), ["T0"]);
    v.players[0].values.insert("speech".into(), 40.0);
    h.set_view(v.clone());
    now = at + 5.0;
    let mut say = |h: &mut Host, npc: &Victim, topic: &str| {
        now += 0.2;
        h.emit(Event::Dialogue { who: ann.clone(), topic: topic.into(), speaker: npc.clone() });
        h.tick(clock(now), 8.0);
        (acts(h), now)
    };
    say(&mut h, &sunny, "T0");
    assert_eq!(listed(&mut h, &sunny), ["T1", "T2"]);
    say(&mut h, &sunny, "T1");
    let (a, at) = say(&mut h, &sunny, "T3");
    assert!(a.contains(&Action::Notify { session: 7, text: "Quest taken: Drawn".into() }), "{a:?}");
    assert!(a.contains(&Action::Notify { session: 7, text: "Drawn: go to: Camp".into() }), "{a:?}");
    assert_eq!(listed(&mut h, &sunny), Vec::<&str>::new());
    // Far from the point nothing; at it, the enemies of the next goal appear there.
    h.tick(clock(at + 3.0), 8.0);
    assert_eq!(acts(&mut h), vec![]);
    v.players[0].pos = [1100.0, 0.0, 0.0];
    h.set_view(v.clone());
    h.tick(clock(at + 5.0), 8.0);
    assert_eq!(acts(&mut h), vec![Action::Notify { session: 7, text: "Drawn: Clear the camp".into() }]);
    h.tick(clock(at + 8.0), 8.0);
    let a = acts(&mut h);
    let tag = a.iter().find_map(|a| if let Action::Despawn { tag } = a { Some(tag.clone()) } else { None }).expect("those of before go first");
    assert!(tag.starts_with("q:drawn:"));
    assert!(a.contains(&Action::Spawn { form: "NVCrGecko".into(), count: 2, at: Target::Spot { cell: "WastelandNV".into(), pos: [1000.0, 0.0, 0.0], yaw: 0.0, lean: [0.0; 2] }, tag: Some(tag.clone()) }), "{a:?}");
    h.spawned("quests", &tag, &[0xFF00_0001, 0xFF00_0002]);
    v.tagged.insert(("quests".into(), tag.clone()), 2);
    h.set_view(v.clone());
    // One of the world's own of the same kind does not count; hers do, whoever kills them.
    let gecko = |reference| Victim { reference, base: 1, edid: "NVCrGecko".into(), name: "Gecko".into() };
    h.emit(Event::Kill { killer: Some(ann.clone()), victim: gecko(0xFF00_0009) });
    h.emit(Event::Kill { killer: None, victim: gecko(0xFF00_0001) });
    h.tick(clock(at + 9.0), 8.0);
    assert_eq!(acts(&mut h), vec![Action::Notify { session: 7, text: "Drawn: Clear the camp (1 of 2)".into() }]);
    let j = {
        h.emit(Event::PlayerReady { who: ann.clone() });
        h.tick(clock(at + 12.0), 8.0);
        journal_of(&mut h).unwrap()
    };
    let q = j.iter().find(|q| q.id == "drawn").unwrap();
    assert_eq!(q.objectives, vec![("go to: Camp".to_string(), true), ("Clear the camp (1 of 2)".to_string(), false)]);
    // Only the goal still to do is marked on the map.
    assert_eq!(q.marks, vec![JournalAt::Place(Target::Spot { cell: "WastelandNV".into(), pos: [1000.0, 0.0, 0.0], yaw: 0.0, lean: [0.0; 2] })]);
    h.emit(Event::Kill { killer: Some(ann.clone()), victim: gecko(0xFF00_0002) });
    h.tick(clock(at + 13.0), 8.0);
    h.tick(clock(at + 15.0), 8.0);
    let all: Vec<Action> = h.take_actions().into_iter().map(|a| a.2).collect();
    assert!(all.contains(&Action::Notify { session: 7, text: "Drawn: talk to Easy Pete".into() }));
    let marks: Vec<&JournalAt> = all.iter().filter_map(|a| if let Action::Journal { quests, .. } = a { Some(quests) } else { None }).flatten().filter(|q| q.id == "drawn").flat_map(|q| &q.marks).collect();
    assert_eq!(marks, [&JournalAt::Npc("GSEasyPete".into())]);
    // Another NPC's: with no opening line his answers are listed at once, one of them for
    // who has the hides; it takes them, pays and ends the quest.
    assert_eq!(listed(&mut h, &pete), ["T5"]);
    v.players[0].items.push(("GeckoHide".into(), 3));
    h.set_view(v.clone());
    assert_eq!(listed(&mut h, &pete), ["T4", "T5"]);
    h.emit(Event::Dialogue { who: ann.clone(), topic: "T4".into(), speaker: pete.clone() });
    h.tick(clock(at + 15.2), 8.0);
    let a = acts(&mut h);
    assert!(a.contains(&Action::Take { session: 7, item: "GeckoHide".into(), count: 3, why: "quest drawn".into() }), "{a:?}");
    // The answer's caps and the ending's reward, in one.
    assert!(a.contains(&Action::Reward { session: 7, xp: 50, caps: 110 }), "{a:?}");
    // The ending's perk, which its words leave to the server.
    assert!(a.contains(&Action::Perk { session: 7, perk: "Toughness".into() }), "{a:?}");
    assert!(a.contains(&Action::Tell { session: 7, text: "Reward: 100 caps, 50 XP".into() }), "{a:?}");
    // Done for good; the bodies go some minutes later.
    assert_eq!(listed(&mut h, &pete), Vec::<&str>::new());
    assert_eq!(listed(&mut h, &sunny), Vec::<&str>::new());
    h.tick(clock(at + 400.0), 8.0);
    assert!(acts(&mut h).contains(&Action::Despawn { tag }));
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// An answer marked as a goodbye (`bye`, §26.301) leads on, but the talk is over with it: the
/// next node waits for a new one, and with the quest not taken all begins anew.
#[test]
fn a_goodbye_leads_on_after_the_talk() {
    let dir = shipped_quests("bye");
    std::fs::write(dir.join("quests/quests/bye.toml"), include_str!("bye-quest.toml")).unwrap();
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let ann = Who { character: "ann-1".into(), ..who(7, "Ann") };
    let sunny = Victim { reference: 0x0A00_0001, base: 0x0A00_0002, edid: "GSSunnySmiles".into(), name: "Sunny".into() };
    let pete = Victim { reference: 0x0A00_0003, base: 0x0A00_0004, edid: "GSEasyPete".into(), name: "Pete".into() };
    h.set_view(one_player());
    let listed = |h: &mut Host, npc: &Victim| -> Vec<&'static str> { ["B0", "B1", "B2", "B3", "B4", "B5", "B6", "B7"].into_iter().filter(|t| h.gate(t, &ann, npc)).collect() };
    let mut now = 1.0;
    let mut say = |h: &mut Host, npc: &Victim, topic: &str| {
        now += 0.2;
        h.emit(Event::Dialogue { who: ann.clone(), topic: topic.into(), speaker: npc.clone() });
        h.tick(clock(now), 8.0);
        acts(h)
    };
    assert_eq!(listed(&mut h, &sunny), ["B0"], "{:?}", h.take_log());
    say(&mut h, &sunny, "B0");
    assert_eq!(listed(&mut h, &sunny), ["B1", "B2"]);
    // To her own next node, the quest not taken: at the beginning again, not at that node.
    assert_eq!(say(&mut h, &sunny, "B1"), vec![]);
    assert_eq!(listed(&mut h, &sunny), ["B0"]);
    // To another NPC: the quest is taken as with no goodbye.
    say(&mut h, &sunny, "B0");
    let a = say(&mut h, &sunny, "B2");
    assert!(a.contains(&Action::Notify { session: 7, text: "Quest taken: Bye".into() }), "{a:?}");
    // Taken, to his own next node: he is at it, and the player opens it in a new talk.
    say(&mut h, &pete, "B4");
    assert_eq!(listed(&mut h, &pete), ["B5"]);
    say(&mut h, &pete, "B5");
    assert_eq!(listed(&mut h, &pete), ["B6"]);
    say(&mut h, &pete, "B6");
    assert_eq!(listed(&mut h, &pete), ["B7"]);
    let a = say(&mut h, &pete, "B7");
    assert!(a.contains(&Action::Reward { session: 7, xp: 0, caps: 10 }), "{a:?}");
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// Things to use (`use`, §26.303): a placed one by its plugin and number, one the package
/// keeps at a point. Who cannot is told so; each thing is paid for and counts once.
#[test]
fn a_quest_s_things_are_used() {
    let dir = shipped_quests("use");
    let p = dir.join("quests");
    std::fs::create_dir_all(p.join("points")).unwrap();
    std::fs::write(p.join("points/camp.toml"), "id = 'camp'\nname = 'Camp'\ncell = 'WastelandNV'\nx = 1000.0\ny = 0.0\nz = 0.0\n").unwrap();
    std::fs::write(p.join("quests/power.toml"), include_str!("use-quest.toml")).unwrap();
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let placed = "falloutnv.esm:123456";
    assert!(h.uses().contains(&(placed.into(), "quests".into())), "{:?}", h.uses());
    let ann = Who { character: "ann-1".into(), ..who(7, "Ann") };
    let sunny = Victim { reference: 0x0A00_0001, base: 0x0A00_0002, edid: "GSSunnySmiles".into(), name: "Sunny".into() };
    let mut v = one_player();
    v.players[0].values.insert("repair".into(), 20.0);
    v.players[0].items.push(("SpareParts".into(), 2));
    h.set_view(v.clone());
    let mut now = 1.0;
    let mut step = |h: &mut Host, v: &View, secs: f64, events: Vec<Event>| -> Vec<Action> {
        h.set_view(v.clone());
        for e in events {
            h.emit(e);
        }
        now += secs;
        h.tick(clock(now), 8.0);
        acts(h)
    };
    let used = |name: &str, tag: &str| vec![Event::Use { who: ann.clone(), package: "quests".into(), reference: 0x0A00_0009, name: name.into(), tag: tag.into() }];
    let told = |text: &str| Action::Notify { session: 7, text: text.into() };
    // The one of the package's own stands at its point.
    let mut a = step(&mut h, &v, 0.5, vec![]);
    a.extend(step(&mut h, &v, 2.0, vec![]));
    assert!(a.iter().any(|a| matches!(a, Action::Spawn { form, count: 1, tag: Some(t), .. } if form == "FakePump" && t == "chest:@camp")), "{a:?}");
    // Used before the quest is taken: nothing.
    assert!(!step(&mut h, &v, 0.2, used(placed, "")).iter().any(|a| matches!(a, Action::Notify { .. } | Action::Take { .. })));
    for topic in ["U0", "U1"] {
        assert!(h.gate(topic, &ann, &sunny), "{topic}: {:?}", h.take_log());
        a = step(&mut h, &v, 0.2, vec![Event::Dialogue { who: ann.clone(), topic: topic.into(), speaker: sunny.clone() }]);
    }
    assert!(a.contains(&told("Power: use: Fuse box, Pump")), "{a:?}");
    // The skill is too low: its own words, nothing taken.
    assert_eq!(step(&mut h, &v, 0.2, used(placed, "")), vec![told("Power: You do not know how.")]);
    v.players[0].values.insert("repair".into(), 40.0);
    let a = step(&mut h, &v, 0.2, used(placed, ""));
    assert!(a.contains(&Action::Take { session: 7, item: "SpareParts".into(), count: 1, why: "quest power".into() }), "{a:?}");
    // The same one again, and one that is none of the quest's: nothing.
    assert!(!step(&mut h, &v, 0.2, used(placed, "")).iter().any(|a| matches!(a, Action::Take { .. })));
    assert!(!step(&mut h, &v, 0.2, used("falloutnv.esm:654321", "")).iter().any(|a| matches!(a, Action::Take { .. })));
    // The last one: on to the ending, which pays.
    let mut a = step(&mut h, &v, 0.2, used("", "chest:@camp"));
    a.extend(step(&mut h, &v, 2.0, vec![]));
    a.extend(step(&mut h, &v, 2.0, vec![]));
    assert_eq!(a.iter().filter(|a| matches!(a, Action::Take { .. })).count(), 1, "{a:?}");
    assert!(a.contains(&Action::Reward { session: 7, xp: 0, caps: 100 }), "{a:?}");
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// Two players of a party side by side (sessions 7 and 8), a third of none (9) with them.
fn a_party() -> View {
    let mut v = one_player();
    v.players[0].character = "Ann-1".into();
    v.players.push(PlayerView { session: 8, slot: 2, character: "Bob-1".into(), name: "Bob".into(), ready: true, level: 3, ..Default::default() });
    v.players.push(PlayerView { session: 9, slot: 3, character: "Cid-1".into(), name: "Cid".into(), ready: true, level: 3, ..Default::default() });
    for (i, p) in v.players.iter_mut().enumerate() {
        (p.place, p.cell) = ("WastelandNV".into(), format!("WastelandNV {i},0"));
        p.pos = [i as f32 * 1000.0, 0.0, 0.0];
    }
    for p in &mut v.players[..2] {
        (p.party, p.party_members) = (1, vec![7, 8]);
    }
    v
}

/// The terms of a quest (§26.288, lib/terms.luau): a party's quest is taken by those near,
/// goes on for all of them and pays each; a shared cooldown shuts it for everyone else from
/// the taking, over a reload, and is over when it is given up; a faction is asked for.
#[test]
fn the_terms_of_a_quest() {
    let dir = shipped_quests("terms");
    let manifest = dir.join("quests/package.toml");
    let text = std::fs::read_to_string(&manifest).unwrap();
    std::fs::write(&manifest, text + "\n" + include_str!("party-quests.toml")).unwrap();
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let (ann, bob, cid) = (who(7, "Ann"), who(8, "Bob"), who(9, "Cid"));
    let npc = Victim { reference: 0x0A00_0001, base: 0x0A00_0002, edid: "GSSunnySmiles".into(), name: "Sunny".into() };
    let mut now = 1.0;
    let mut step = |h: &mut Host, events: Vec<Event>| -> Vec<Action> {
        for e in events {
            h.emit(e);
        }
        now += 0.5;
        h.tick(clock(now), 8.0);
        acts(h)
    };
    let say = |w: &Who, topic: &str| vec![Event::Dialogue { who: w.clone(), topic: topic.into(), speaker: npc.clone() }];
    let told = |a: &[Action], s: u64| a.iter().filter_map(|a| if let Action::Notify { session, text } = a { (*session == s).then(|| text.clone()) } else { None }).collect::<Vec<_>>();
    let mut v = a_party();
    h.set_view(v.clone());

    // In no party it is not listed, and why is told once.
    assert!(!h.gate("CullOffer", &cid, &npc) && !h.gate("CullOffer", &cid, &npc));
    assert_eq!(told(&step(&mut h, vec![]), 9), ["Cull: Only for a party: 2 players at least"]);
    assert!(!h.gate("CullOffer", &cid, &npc));
    assert!(step(&mut h, vec![]).is_empty());
    // Of a party whose other member is far: neither.
    v.players[1].pos = [20_000.0, 0.0, 0.0];
    h.set_view(v.clone());
    assert!(!h.gate("CullOffer", &ann, &npc));
    assert_eq!(told(&step(&mut h, vec![]), 7), ["Cull: Your party needs 2 players near you who can take it, there are 1"]);
    // Side by side both have it as one takes it.
    v.players[1].pos = [1000.0, 0.0, 0.0];
    h.set_view(v.clone());
    assert!(h.gate("CullOffer", &ann, &npc), "{:?}", h.take_log());
    let a = step(&mut h, say(&ann, "CullOffer"));
    assert_eq!((told(&a, 7), told(&a, 8)), (vec!["Quest taken: Cull".to_string()], vec!["Quest taken: Cull".to_string()]));
    // Everyone else waits from now on, a party too, over a reload of the scripts.
    (v.players[2].party, v.players[2].party_members) = (2, vec![9, 10]);
    v.players.push(PlayerView { session: 10, slot: 4, character: "Dan-1".into(), name: "Dan".into(), party: 2, party_members: vec![9, 10], ..v.players[2].clone() });
    h.set_view(v.clone());
    h.reload("quests").unwrap();
    assert!(!h.gate("CullOffer", &cid, &npc));
    assert_eq!(told(&step(&mut h, vec![]), 9), ["Cull: Someone has taken this already: free in 10 min"]);
    // One gives it up: the other is still at it. Both: it is free.
    let drop = |name: &str| Event::Command { who: None, package: "quests".into(), name: "quest".into(), args: vec!["drop".into(), "cull".into(), name.into()], line: format!("drop cull {name}") };
    step(&mut h, vec![drop("Ann")]);
    assert!(!h.gate("CullOffer", &cid, &npc));
    step(&mut h, vec![drop("Bob")]);
    assert!(h.gate("CullOffer", &cid, &npc), "{:?}", h.take_log());
    // Taken anew: the kills of either count for both, and one turning it in pays both.
    step(&mut h, say(&bob, "CullOffer"));
    let gecko = |w: &Who| Event::Kill { killer: Some(w.clone()), victim: Victim { edid: "NVCrGecko".into(), ..npc.clone() } };
    let a = step(&mut h, vec![gecko(&ann), gecko(&bob)]);
    assert_eq!(told(&a, 7), ["Cull: 1 of 2", "Cull: done, go back for your reward"]);
    assert_eq!(told(&a, 7), told(&a, 8));
    let a = step(&mut h, say(&ann, "CullDone"));
    for session in [7, 8] {
        assert!(a.contains(&Action::Reward { session, xp: 0, caps: 10 }), "{a:?}");
    }
    assert!(!h.gate("CullDone", &bob, &npc) && !h.gate("CullOffer", &ann, &npc) && !h.gate("CullOffer", &cid, &npc));
    step(&mut h, vec![]);

    // The items are the party's together.
    let a = step(&mut h, say(&ann, "ScrapOffer"));
    assert_eq!(told(&a, 8), ["Quest taken: Scrap"]);
    v.players[0].items.push(("Scrap".into(), 3));
    v.players[1].items.push(("Scrap".into(), 4));
    h.set_view(v.clone());
    assert!(h.gate("ScrapDone", &bob, &npc));
    let a = step(&mut h, say(&bob, "ScrapDone"));
    let take = |session, count| Action::Take { session, item: "Scrap".into(), count, why: "quest scrap".into() };
    assert!(a.contains(&take(8, 4)) && a.contains(&take(7, 1)), "{a:?}");
    assert_eq!(a.iter().filter(|a| matches!(a, Action::Reward { caps: 20, .. })).count(), 2, "{a:?}");

    // A faction: by its name, in any letters, or any at all.
    assert!(!h.gate("GuardOffer", &ann, &npc) && !h.gate("MemberOffer", &ann, &npc));
    let a = step(&mut h, vec![]);
    assert_eq!(told(&a, 7), ["Guard: Only for the faction Desert Rangers", "Member: You need to be in a faction"]);
    v.players[0].faction = "desert rangers".into();
    v.players[1].faction = "Others".into();
    h.set_view(v.clone());
    assert!(h.gate("GuardOffer", &ann, &npc) && h.gate("MemberOffer", &ann, &npc));
    assert!(!h.gate("GuardOffer", &bob, &npc) && h.gate("MemberOffer", &bob, &npc));
    v.players[0].level = 1;
    h.set_view(v.clone());
    assert!(!h.gate("MemberOffer", &ann, &npc), "its level is asked for too");
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// A quest of nodes for a party (§26.288): its members at the same node go on together, and
/// the enemies of a goal appear once for all of them.
#[test]
fn a_party_goes_through_the_nodes_together() {
    let dir = shipped_quests("party-graph");
    let p = dir.join("quests");
    std::fs::create_dir_all(p.join("points")).unwrap();
    std::fs::write(p.join("points/camp.toml"), "id = 'camp'\nname = 'Camp'\ncell = 'WastelandNV'\nx = 1000.0\ny = 0.0\nz = 0.0\n").unwrap();
    std::fs::write(p.join("quests/drawn.toml"), include_str!("graph-quest.toml").replacen("kind = \"graph\"", "kind = \"graph\"\ngroup = true\ngroup_min = 2", 1)).unwrap();
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let (ann, bob) = (who(7, "Ann"), who(8, "Bob"));
    let sunny = Victim { reference: 0x0A00_0001, base: 0x0A00_0002, edid: "GSSunnySmiles".into(), name: "Sunny".into() };
    let pete = Victim { reference: 0x0A00_0003, base: 0x0A00_0004, edid: "GSEasyPete".into(), name: "Pete".into() };
    let mut v = a_party();
    v.players[0].pos = [-5000.0, 0.0, 0.0];
    v.players[1].pos = [-5000.0, 0.0, 0.0];
    h.set_view(v.clone());
    h.tick(clock(1.0), 8.0);
    for (i, topic) in ["T0", "T1", "T3"].into_iter().enumerate() {
        assert!(h.gate(topic, &ann, &sunny), "{topic}: {:?}", h.take_log());
        h.emit(Event::Dialogue { who: ann.clone(), topic: topic.into(), speaker: sunny.clone() });
        h.tick(clock(1.2 + i as f64 * 0.2), 8.0);
    }
    let a = acts(&mut h);
    for session in [7, 8] {
        assert!(a.contains(&Action::Notify { session, text: "Drawn: go to: Camp".into() }), "{a:?}");
    }
    // One comes to the camp: both are at the next goal, and its two geckos come once.
    v.players[0].pos = [1100.0, 0.0, 0.0];
    v.players[1].pos = [-500.0, 0.0, 0.0];
    h.set_view(v.clone());
    let mut all = Vec::new();
    for t in [4.0, 6.0, 8.0, 10.0] {
        h.tick(clock(t), 8.0);
        all.extend(acts(&mut h));
    }
    assert!(all.contains(&Action::Notify { session: 8, text: "Drawn: Clear the camp".into() }), "{all:?}");
    let tags: Vec<String> = all.iter().filter_map(|a| if let Action::Spawn { tag, .. } = a { tag.clone() } else { None }).collect();
    assert_eq!(tags.len(), 1, "{all:?}");
    h.spawned("quests", &tags[0], &[0xFF00_0001, 0xFF00_0002]);
    v.tagged.insert(("quests".into(), tags[0].clone()), 2);
    h.set_view(v.clone());
    for reference in [0xFF00_0001, 0xFF00_0002] {
        h.emit(Event::Kill { killer: Some(bob.clone()), victim: Victim { reference, base: 1, edid: "NVCrGecko".into(), name: "Gecko".into() } });
    }
    h.tick(clock(12.0), 8.0);
    h.tick(clock(14.0), 8.0);
    let a = acts(&mut h);
    for session in [7, 8] {
        assert!(a.contains(&Action::Notify { session, text: "Drawn: talk to Easy Pete".into() }), "{a:?}");
    }
    // The hides are looked for with both; the pay is each one's.
    v.players[0].items.push(("GeckoHide".into(), 1));
    v.players[1].items.push(("GeckoHide".into(), 2));
    h.set_view(v.clone());
    assert!(h.gate("T4", &bob, &pete), "{:?}", h.take_log());
    h.emit(Event::Dialogue { who: bob.clone(), topic: "T4".into(), speaker: pete.clone() });
    h.tick(clock(14.2), 8.0);
    let a = acts(&mut h);
    for (session, count) in [(8, 2), (7, 1)] {
        assert!(a.contains(&Action::Take { session, item: "GeckoHide".into(), count, why: "quest drawn".into() }), "{a:?}");
        assert!(a.contains(&Action::Reward { session, xp: 50, caps: 110 }), "{a:?}");
    }
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// The closed dungeon of the quest editor's own files (`dungeon-quest.toml`, its place and
/// its points), in the package `dir`.
fn put_dungeon(dir: &Path, quest: &str, place: &str) {
    let p = dir.join("quests");
    let point = |id: &str, cell: &str, x: f32| std::fs::write(p.join(format!("points/{id}.toml")), format!("id = '{id}'\nname = '{id}'\ncell = '{cell}'\nx = {x:?}\ny = 0.0\nz = 0.0\nyaw = 90.0\n")).unwrap();
    for d in ["points", "places", "quests"] {
        std::fs::create_dir_all(p.join(d)).unwrap();
    }
    point("cellar_in", "FakeCellar", 0.0);
    point("cellar_1", "FakeCellar", 2000.0);
    point("cellar_yard", "WastelandNV", -500.0);
    std::fs::write(p.join("places/cellar.toml"), place).unwrap();
    std::fs::write(p.join("quests/cellar_job.toml"), quest).unwrap();
}

fn windows(a: &[Action]) -> Vec<(u64, String, Vec<String>)> {
    a.iter().filter_map(|a| if let Action::Window { session, window } = a { Some((*session, window.id.clone(), window.list.clone())) } else { None }).collect()
}

/// A closed dungeon a party takes from an NPC (26.289): moved in together, nobody else
/// comes in, the package loaded again in the middle ends nothing, who falls has lost it, and
/// the one who cleared it goes out by the entrance and is paid at the giver.
#[test]
fn a_party_clears_a_closed_dungeon() {
    let dir = shipped_quests("dungeon");
    put_dungeon(&dir, include_str!("dungeon-quest.toml"), include_str!("dungeon-place.toml"));
    let mut h = Host::new(&dir, Limits { hook: Duration::from_millis(200), call: Duration::from_millis(200), ..Limits::default() });
    assert_eq!(h.load_all(), vec!["quests".to_string()], "{:?}", h.take_log());
    let (ann, bob, cid) = (who(7, "Ann"), who(8, "Bob"), who(9, "Cid"));
    let sunny = Victim { reference: 0x0A00_0001, base: 0x0A00_0002, edid: "GSSunnySmiles".into(), name: "Sunny".into() };
    let mut v = a_party();
    v.players[1].level = 9;
    let mut now = 1.0;
    let mut step = |h: &mut Host, v: &View, secs: f64, events: Vec<Event>| -> Vec<Action> {
        h.set_view(v.clone());
        for e in events {
            h.emit(e);
        }
        now += secs;
        h.tick(clock(now), 8.0);
        acts(h)
    };
    let say = |w: &Who, topic: &str| vec![Event::Dialogue { who: w.clone(), topic: topic.into(), speaker: sunny.clone() }];
    let (offer, done) = ("MPE_cellar_job_Offer", "MPE_cellar_job_Done");
    step(&mut h, &v, 0.5, vec![]);
    assert!(h.gate(offer, &ann, &sunny) && !h.gate(done, &ann, &sunny), "{:?}", h.take_log());
    let a = step(&mut h, &v, 0.5, say(&ann, offer));
    // By the best of them it is the hard one, in a cell as authored, every container filled.
    let spot = |cell: &str, x: f32| Target::Spot { cell: cell.into(), pos: [x, 0.0, 0.0], yaw: 90f32.to_radians(), lean: [0.0; 2] };
    let spawned: Vec<(&Target, &str)> = a.iter().filter_map(|x| if let Action::Spawn { form, at, tag: Some(t), .. } = x { (form == "FakeRaider").then_some((at, t.as_str())) } else { None }).collect();
    assert_eq!(spawned.len(), 5, "{a:?} {:?}", h.take_log());
    assert_eq!((spawned[0].0, spawned[1].0, spawned[2].0), (&spot("FakeCellar", 2000.0), &Target::Reference("FakeCellarSpawn02".into()), &spot("FakeCellar", 2000.0)));
    let tag = spawned[0].1.to_string();
    assert!(a.contains(&Action::ResetCell { cell: "FakeCellar".into() }) && a.contains(&Action::Fill { containers: String::new(), preset: "ware-ammo-2".into(), cell: Some("FakeCellar".into()) }), "{a:?}");
    for s in [7, 8] {
        assert!(a.contains(&Action::Teleport { session: s, to: spot("FakeCellar", 0.0) }), "{a:?}");
    }
    h.spawned("quests", &tag, &[1, 2, 3, 4, 5]);
    v.tagged.insert(("quests".into(), tag.clone()), 5);
    for p in &mut v.players[..2] {
        (p.cell, p.place, p.pos) = ("FakeCellar".into(), "FakeCellar".into(), [0.0; 3]);
    }
    assert!(step(&mut h, &v, 3.0, vec![]).is_empty(), "coming in is not going out: {:?}", h.take_log());
    // Another may ask for it, and is told; walked in, it is put out.
    assert!(h.gate(offer, &cid, &sunny));
    let a = step(&mut h, &v, 0.5, say(&cid, offer));
    assert!(matches!(a.as_slice(), [Action::Notify { session: 9, text }] if text.starts_with("Others are inside: free in ")), "{a:?}");
    let a = step(&mut h, &v, 0.5, vec![Event::CellEnter { who: cid.clone(), cell: "FakeCellar".into(), from: "WastelandNV 2,0".into() }]);
    assert!(a.contains(&Action::Teleport { session: 9, to: spot("WastelandNV", -500.0) }), "{a:?}");
    // Quests published meanwhile: the run goes on.
    v.tagged.insert(("quests".into(), tag.clone()), 2);
    step(&mut h, &v, 0.5, vec![]);
    h.reload("quests").unwrap();
    let a = step(&mut h, &v, 3.0, vec![]);
    assert!(!a.iter().any(|x| matches!(x, Action::Despawn { .. } | Action::ResetCell { .. } | Action::Teleport { .. })), "{a:?}");
    h.take_actions();
    let a = step(&mut h, &v, 2.5, vec![Event::PlayerReady { who: ann.clone() }]);
    assert!(notices(&a).is_empty(), "{a:?}");
    // Bob falls: it is lost to him, and he waits as if it were done.
    let a = step(&mut h, &v, 2.5, vec![Event::Death { who: bob.clone(), killer: None }]);
    assert!(notices(&a).contains(&"Quest failed: The cellar".to_string()), "{a:?} {:?}", h.take_log());
    (v.players[1].cell, v.players[1].place) = ("WastelandNV 1,0".into(), "WastelandNV".into());
    // The last of them falls: Ann is to go back.
    v.tagged.insert(("quests".into(), tag.clone()), 0);
    let a = step(&mut h, &v, 2.5, vec![]);
    assert_eq!(notices(&a), ["The cellar is cleared. Take the loot and leave.", "The cellar: done, turn it in (Sunny Smiles)"], "{:?}", h.take_log());
    assert!(!a.iter().any(|x| matches!(x, Action::Reward { .. })));
    // The way out is the way in, once she has been away from it.
    v.players[0].pos = [900.0, 0.0, 0.0];
    assert!(windows(&step(&mut h, &v, 2.5, vec![])).is_empty());
    v.players[0].pos = [100.0, 0.0, 0.0];
    assert_eq!(windows(&step(&mut h, &v, 2.5, vec![])), [(7, "farm_door".to_string(), vec![])]);
    let a = step(&mut h, &v, 0.1, vec![Event::Ui { who: ann.clone(), package: "quests".into(), window: "farm_door".into(), button: "leave".into(), selected: None, input: None }]);
    assert!(a.contains(&Action::Teleport { session: 7, to: spot("WastelandNV", -500.0) }), "{a:?}");
    (v.players[0].cell, v.players[0].place) = ("WastelandNV 0,0".into(), "WastelandNV".into());
    let a = step(&mut h, &v, 2.5, vec![]);
    assert!(a.contains(&Action::Despawn { tag: tag.clone() }) && a.contains(&Action::ResetCell { cell: "FakeCellar".into() }), "{a:?}");
    // Paid at Sunny's; neither of them can take it again yet.
    assert!(h.gate(done, &ann, &sunny) && !h.gate(done, &bob, &sunny) && !h.gate(offer, &ann, &sunny));
    let a = step(&mut h, &v, 0.5, say(&ann, done));
    assert!(a.contains(&Action::Reward { session: 7, xp: 450, caps: 300 }) && a.iter().any(|x| matches!(x, Action::Give { session: 7, item, count: 2, .. } if item == "Stimpak")), "{a:?}");
    assert!(a.contains(&Action::Perk { session: 7, perk: "Toughness".into() }), "{a:?}");
    assert!(!h.gate(done, &ann, &sunny) && !h.gate(offer, &ann, &sunny) && !h.gate(offer, &bob, &sunny) && h.gate(offer, &cid, &sunny));
    // It rests, then Cid takes it, alone, and the place is taken off the server under his feet.
    let a = step(&mut h, &v, 0.5, say(&cid, offer));
    assert!(notices(&a)[0].starts_with("Others are inside"), "{a:?}");
    let a = step(&mut h, &v, 70.0, say(&cid, offer));
    let a: Vec<Action> = a.into_iter().chain(step(&mut h, &v, 0.5, say(&cid, offer))).collect();
    let Some(Action::Spawn { tag: Some(second), form, .. }) = a.iter().find(|x| matches!(x, Action::Spawn { .. })) else { panic!("{a:?} {:?}", h.take_log()) };
    assert_eq!(form, "FakeGanger", "by his own level the easy one");
    v.players[2].cell = "FakeCellar".into();
    h.set_view(v.clone());
    std::fs::remove_file(dir.join("quests/quests/cellar_job.toml")).unwrap();
    h.reload("quests").unwrap();
    let a = step(&mut h, &v, 0.1, vec![]);
    assert!(a.contains(&Action::Despawn { tag: second.clone() }) && a.contains(&Action::Teleport { session: 9, to: spot("WastelandNV", -500.0) }), "{a:?}");
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}

/// The same dungeon at the notice board, nobody's else to give: a line of the board, its
/// difficulties to pick from, paid as it is cleared; the board's hour holds it and is held by
/// it, but not when it was called off by the server's fault.
#[test]
fn a_closed_dungeon_is_taken_at_the_notice_board() {
    let text = include_str!("dungeon-quest.toml").replace("giver = \"sunny\"", "giver = \"\"").replace("offer = \"MPE_cellar_job_Offer\"\ndone = \"MPE_cellar_job_Done\"\n", "").replace("party = 2\n", "party = 2\nboard = true\nchoose = true\n");
    let place = include_str!("dungeon-place.toml").replace("exit = \"cellar_yard\"\n", "");
    let dir = quests_package("dungeon-board");
    std::fs::write(dir.join("quests/package.toml"), NOTICE).unwrap();
    std::fs::remove_dir_all(dir.join("quests/farms")).unwrap();
    put_dungeon(&dir, &text, &place);
    let mut b = Board::with(&dir);
    let ann = who(7, "Ann");
    b.v.players[0].level = 9;
    let (_, lines) = b.open(&ann);
    assert_eq!(lines.last().unwrap(), "Closed dungeons");
    let line = Some(lines.len() as u32 - 1);
    let a = b.press(&ann, "board", "take", line);
    assert_eq!(windows(&a), [(7, "dungeons".to_string(), vec!["The cellar: from 100 caps, 150 XP".to_string()])], "{:?}", b.h.take_log());
    let a = b.press(&ann, "dungeons", "take", Some(0));
    assert_eq!(windows(&a), [(7, "dungeon_tier".to_string(), vec!["Easy: 3 enemies, 100 caps, 150 XP".to_string(), "Hard: 5 enemies, 300 caps, 450 XP".to_string()])]);
    let tag_of = |a: &[Action]| a.iter().find_map(|x| if let Action::Spawn { tag: Some(t), .. } = x { Some(t.clone()) } else { None }).unwrap_or_else(|| panic!("{a:?}"));
    // None of its enemies appear: called off, and nothing is waited for.
    let tag = tag_of(&b.press(&ann, "dungeon_tier", "take", Some(1)));
    b.v.players[0].cell = "FakeCellar".into();
    b.v.tagged.insert(("quests".into(), tag.clone()), 0);
    b.step(3.0);
    let a = b.step(20.0);
    assert!(notices(&a).contains(&"The cellar: nobody was inside, called off".to_string()), "{a:?}");
    let back = Action::Teleport { session: 7, to: Target::Spot { cell: "Mojave".into(), pos: [10.0, 20.0, 30.0], yaw: 0.0, lean: [0.0; 2] } };
    assert_eq!(a.iter().filter(|x| **x == back).count(), 1, "out once, where she stood: {a:?}");
    b.v.players[0].cell = "Mojave -17,0".into();
    assert!(b.h.take_log().iter().any(|l| l.warn && l.text.contains("none of its animals appeared")));
    // Rested, it is taken anew, cleared and paid at once.
    b.step(61.0);
    b.step(1.0);
    assert!(b.open(&ann).0.starts_with("One job at a time"));
    b.press(&ann, "board", "take", line);
    b.press(&ann, "dungeons", "take", Some(0));
    let a = b.press(&ann, "dungeon_tier", "take", Some(1));
    assert!(a.iter().any(|x| matches!(x, Action::Spawn { form, .. } if form == "FakeRaider")), "{a:?} {:?}", b.h.take_log());
    let tag = tag_of(&a);
    b.h.spawned("quests", &tag, &[1, 2, 3, 4, 5]);
    b.v.tagged.insert(("quests".into(), tag.clone()), 5);
    b.v.players[0].cell = "FakeCellar".into();
    b.step(3.0);
    assert!(b.open(&ann).0.contains("You are clearing a closed place"));
    b.v.tagged.insert(("quests".into(), tag.clone()), 0);
    let a = b.step(3.0);
    assert!(a.contains(&Action::Reward { session: 7, xp: 450, caps: 300 }), "{a:?} {:?}", b.h.take_log());
    // The board holds her for its hour, and the dungeon for its two.
    b.v.players[0].cell = "Mojave -17,0".into();
    b.step(12.0);
    b.step(12.0);
    assert!(notices(&b.press(&ann, "board", "take", line))[0].starts_with("The board has work for you again in "));
    b.step(3700.0);
    b.step(1.0);
    let a = b.press(&ann, "board", "take", line);
    assert!(matches!(windows(&a).as_slice(), [(7, w, l)] if w == "dungeons" && l[0].starts_with("[again in ")), "{a:?}");
    let log = b.h.take_log();
    assert!(!log.iter().any(|l| l.warn), "{log:?}");
}
