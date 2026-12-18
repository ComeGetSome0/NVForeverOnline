//! NVForever's online server window (docs/design/online-server.md §26): starts
//! `nvforever.exe` beside it as an online server with the settings file `server\server.toml`
//! beside it (§26.166; `server.toml` beside it when there is none there, the older layout; or
//! the one named on its command line; a `server.ini` of the builds before online
//! stage 9 is converted to `server.toml` by the server at its start, §26.58), and shows what the server says of itself
//! once a second (players, NPCs, frame time, traffic, the game's clock, memory), its
//! players, its log, and the answers to the commands typed below. The commands are the
//! server's own (`help` lists them; engine/nvforever/src/online/admin.rs); the buttons send
//! the same commands. Closing the window stops the server. `restart` (its button, or typed)
//! keeps the world, and the server tells its players to wait and quits with
//! [`RESTART_EXIT`]; the window then starts it again (online-server.md §26.51).
//!
//! Test aid: `NVF_SERVER_WINDOW_TEST="<seconds>:<what>;…"` does each thing at its time
//! after the window opens: `shot <file.png>` saves the window's picture, `close` closes the
//! window (stopping the server), anything else is sent as a command.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

/// The settings file when the command line names none: `server\server.toml` beside the
/// window (§26.166), else the older `server.toml` (or `.ini`) beside it.
fn default_config(dir: &Path) -> PathBuf {
    let folder = dir.join("server").join("server.toml");
    let older = dir.join("server.toml");
    if folder.is_file() || !(older.is_file() || older.with_extension("ini").is_file()) {
        folder
    } else {
        older
    }
}

/// [`App::settings_file`].
fn settings_file(config: &Path) -> PathBuf {
    let is_ini = config.extension().is_some_and(|e| e.eq_ignore_ascii_case("ini"));
    let toml = config.with_extension("toml");
    if is_ini && toml.is_file() {
        return toml;
    }
    if config.is_file() {
        return config.to_path_buf();
    }
    let ini = config.with_extension("ini");
    if !is_ini && ini.is_file() {
        return ini;
    }
    config.to_path_buf()
}

mod server;
mod update;

use eframe::egui::{self, Color32, RichText};
use server::{Line, Server};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const ICON: &[u8] = include_bytes!("../../nvf-launcher/assets/icon-64.png");

/// Log lines kept.
const LOG_KEPT: usize = 5000;
/// Answers kept.
const REPLIES_KEPT: usize = 500;
/// How long a stopping server has to end by itself before it is ended.
const STOP_WAIT: Duration = Duration::from_secs(15);
/// How long a restarting one has (it keeps the world first: up to 30 s).
const RESTART_WAIT: Duration = Duration::from_secs(60);
/// The exit code of a server that quits to start again (engine/nvforever's
/// `online::server::admin::RESTART_EXIT`).
const RESTART_EXIT: i32 = 75;

fn main() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default().with_title("NVForever Server").with_inner_size([1200.0, 760.0]).with_min_inner_size([860.0, 520.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    let r = eframe::run_native("NVForever Server", options, Box::new(|_| Ok(Box::new(App::new()))));
    // A window that cannot open (a rented server with no graphics card has no OpenGL 2)
    // would end without a word: the reason goes to nvf-server.log beside it (§26.180).
    if let Err(e) = &r {
        if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)) {
            let _ = std::fs::write(dir.join("nvf-server.log"), format!("The server window could not open: {e}\r\nOn a computer with no graphics card (a rented server over Remote Desktop) start nvf-server-cli.exe instead: the same server in a console, with the same commands and updates.\r\n"));
        }
    }
    r
}

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Players,
    Log,
}

struct App {
    dir: PathBuf,
    config: PathBuf,
    server: Option<Server>,
    /// When a stop was asked, for [`STOP_WAIT`].
    stopping: Option<Instant>,
    /// The stop asked is a `restart`: the server starts again once it has ended.
    restarting: bool,
    state: String,
    status: Option<serde_json::Value>,
    log: VecDeque<(String, String)>,
    replies: VecDeque<String>,
    tab: Tab,
    filter: String,
    only_problems: bool,
    command: String,
    history: Vec<String>,
    history_at: Option<usize>,
    /// The quick actions' fields.
    bots: String,
    give_item: String,
    give_count: String,
    spawn_form: String,
    spawn_count: String,
    say: String,
    /// The player picked in the players' list.
    picked: Option<u64>,
    /// Shut down once the server has stopped (the window was asked to close).
    closing: bool,
    /// The test aid's steps (module notes), soonest first, and when the window opened.
    aid: VecDeque<(f32, String)>,
    opened: Instant,
    /// A new build just put in place (§26.169): since when it runs without a status line.
    trial: Option<(Instant, update::Applied)>,
}

/// The test aid's steps (module notes).
fn test_steps() -> VecDeque<(f32, String)> {
    let mut steps: Vec<(f32, String)> = std::env::var("NVF_SERVER_WINDOW_TEST")
        .unwrap_or_default()
        .split(';')
        .filter_map(|s| s.split_once(':').and_then(|(t, w)| Some((t.trim().parse().ok()?, w.trim().to_string()))))
        .collect();
    steps.sort_by(|a, b| a.0.total_cmp(&b.0));
    steps.into()
}

impl App {
    fn new() -> App {
        let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."));
        let config = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| default_config(&dir));
        let mut app = App {
            dir,
            config,
            server: None,
            stopping: None,
            restarting: false,
            state: "stopped".into(),
            status: None,
            log: VecDeque::new(),
            replies: VecDeque::new(),
            tab: Tab::Players,
            filter: String::new(),
            only_problems: false,
            command: String::new(),
            history: Vec::new(),
            history_at: None,
            bots: "10".into(),
            give_item: "Stimpak".into(),
            give_count: "1".into(),
            spawn_form: String::new(),
            spawn_count: "1".into(),
            say: String::new(),
            picked: None,
            closing: false,
            aid: test_steps(),
            opened: Instant::now(),
            trial: None,
        };
        app.start();
        app
    }

    fn exe(&self) -> PathBuf {
        self.dir.join(if cfg!(windows) { "nvforever.exe" } else { "nvforever" })
    }

    /// The settings file there is: the one named, the `.toml` an `.ini` named was converted
    /// to, or the `.ini` beside a `.toml` named that the server converts at its start.
    fn settings_file(&self) -> PathBuf {
        settings_file(&self.config)
    }

    fn start(&mut self) {
        if self.server.is_some() {
            return;
        }
        if !self.settings_file().is_file() {
            self.state = format!("no settings file at {}", self.config.display());
            return;
        }
        // A new build the server took (§26.169): put in place before it starts.
        match update::apply(&self.dir) {
            Ok(Some(a)) => {
                self.note(format!("update: build {} put in place over {} ({} files put, {} removed; the old ones and the database in {})", a.id, a.from, a.put, a.removed, a.backup.display()));
                if a.window {
                    self.note("update: this window is new too: close it and open it again to use it".into());
                }
                self.trial = Some((Instant::now(), a));
            }
            Ok(None) => {}
            Err(e) => self.note(format!("update: {e}")),
        }
        // Its time to the first status line counts from this start (it may have been stopped
        // by hand before one).
        if let Some((since, _)) = self.trial.as_mut() {
            *since = Instant::now();
        }
        match Server::start(&self.exe(), &self.config, true) {
            Ok(s) => {
                self.server = Some(s);
                self.status = None;
                self.stopping = None;
                self.state = "starting".into();
                self.note(format!("server started with {}", self.config.display()));
            }
            // A new build's program Windows cannot even start: undone as well.
            Err(e) => match self.trial.take() {
                Some((_, a)) => self.undo_update(&a, &e),
                None => self.state = e,
            },
        }
    }

    fn stop(&mut self) {
        if self.server.is_some() && self.stopping.is_none() {
            self.send("stop");
            self.stopping = Some(Instant::now());
            self.state = "stopping".into();
        }
    }

    fn restart(&mut self) {
        if self.server.is_some() && self.stopping.is_none() {
            self.send("restart");
        }
    }

    fn note(&mut self, text: String) {
        self.replies.push_back(format!("-- {text}"));
    }

    fn send(&mut self, line: &str) {
        let line = line.trim();
        if line.is_empty() {
            return;
        }
        self.replies.push_back(format!("> {line}"));
        // Typed or by its button: the window starts the server again once it has ended.
        if line.eq_ignore_ascii_case("restart") && self.server.is_some() && self.stopping.is_none() {
            self.restarting = true;
            self.stopping = Some(Instant::now());
            self.state = "restarting".into();
        }
        let sent = match self.server.as_mut() {
            Some(s) => s.send(line),
            None => Err("the server is not running".into()),
        };
        if let Err(e) = sent {
            self.note(e);
        }
        if self.history.last().map(String::as_str) != Some(line) {
            self.history.push(line.to_string());
        }
        self.history_at = None;
    }

    /// Take what the server said, and see whether it ended.
    fn poll(&mut self) {
        let Some(s) = self.server.as_mut() else { return };
        let lines: Vec<Line> = s.lines.try_iter().take(2000).collect();
        let ended = s.ended();
        for l in lines {
            match l {
                Line::Reply(r) => self.replies.push_back(r),
                Line::Status(v) => {
                    if let Some((_, a)) = self.trial.take() {
                        self.replies.push_back(format!("-- update: build {} runs", a.id));
                    }
                    self.status = Some(v);
                    if self.stopping.is_none() {
                        self.state = "running".into();
                    }
                }
                Line::Log { level, text } => self.log.push_back((level, text)),
            }
        }
        while self.log.len() > LOG_KEPT {
            self.log.pop_front();
        }
        while self.replies.len() > REPLIES_KEPT {
            self.replies.pop_front();
        }
        let wait = if self.restarting { RESTART_WAIT } else { STOP_WAIT };
        // A new build that ended by itself before its first status line, or sent none in
        // update::TRIAL: undone, and the old one started.
        let failed = match (&self.trial, ended) {
            (Some(_), Some(code)) if self.stopping.is_none() => Some(format!("it ended (exit code {})", code.map_or("none".into(), |c| c.to_string()))),
            (Some((at, _)), None) if at.elapsed() > update::TRIAL => Some(format!("it said nothing for {} s", update::TRIAL.as_secs())),
            _ => None,
        };
        if let Some(why) = failed {
            if let Some((_, a)) = self.trial.take() {
                self.undo_update(&a, &why);
                return;
            }
        }
        if let Some(code) = ended {
            self.server = None;
            self.stopping = None;
            self.state = format!("stopped (exit code {})", code.map_or("none".into(), |c| c.to_string()));
            let state = self.state.clone();
            self.note(state);
            self.again(code == Some(RESTART_EXIT));
        } else if self.stopping.is_some_and(|t| t.elapsed() > wait) {
            if let Some(s) = self.server.as_mut() {
                s.kill();
            }
            self.server = None;
            self.stopping = None;
            self.state = "stopped (ended: it did not stop by itself)".into();
            let state = self.state.clone();
            self.note(state);
            self.again(false);
        }
    }

    /// A new build that did not start (`why`): the old one and its database put back, and
    /// started, unless the window is closing.
    fn undo_update(&mut self, a: &update::Applied, why: &str) {
        if let Some(s) = self.server.as_mut() {
            s.kill();
        }
        self.server = None;
        self.stopping = None;
        self.restarting = false;
        match update::rollback(&self.dir, a) {
            Ok(()) => self.note(format!("update: build {} did not start ({why}): build {} and its database are back", a.id, a.from)),
            Err(e) => self.note(format!("update: build {} did not start ({why}), and putting {} back failed: {e} (the backup: {})", a.id, a.from, a.backup.display())),
        }
        if !self.closing {
            self.start();
        }
    }

    /// After the server ended: started again when a restart was asked (here or at its
    /// console: `exit_code_says`), unless the window is closing.
    fn again(&mut self, exit_code_says: bool) {
        let restart = std::mem::take(&mut self.restarting) || exit_code_says;
        if restart && !self.closing {
            self.note("the server starts again".into());
            self.start();
        }
    }

    fn stat(&self, key: &str) -> String {
        match self.status.as_ref().map(|s| &s[key]) {
            None | Some(serde_json::Value::Null) => "n/a".into(),
            Some(serde_json::Value::String(s)) => s.clone(),
            // A whole number without its ".0".
            Some(serde_json::Value::Number(n)) if n.as_f64().is_some_and(|f| f.fract() == 0.0 && f.abs() < 1e15) => format!("{}", n.as_f64().unwrap_or(0.0) as i64),
            Some(v) => v.to_string(),
        }
    }

    fn players(&self) -> Vec<serde_json::Value> {
        self.status.as_ref().and_then(|s| s["players"].as_array().cloned()).unwrap_or_default()
    }

    /// The picked player's name for a command, or the first player's.
    fn who(&self) -> Option<String> {
        let players = self.players();
        let p = players.iter().find(|p| p["id"].as_u64() == self.picked).or(players.first())?;
        p["id"].as_u64().map(|id| id.to_string())
    }

    /// The test aid's steps that are due (module notes).
    fn test_aid(&mut self, ctx: &egui::Context) {
        let now = self.opened.elapsed().as_secs_f32();
        while self.aid.front().is_some_and(|(t, _)| *t <= now) {
            let (_, what) = self.aid.pop_front().expect("checked");
            if let Some(path) = what.strip_prefix("shot ") {
                let path = PathBuf::from(path.trim());
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    let [w, h] = img.size;
                    let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                    match image::save_buffer(&path, &rgba, w as u32, h as u32, image::ColorType::Rgba8) {
                        Ok(()) => println!("nvf-server: screenshot saved to {}", path.display()),
                        Err(e) => eprintln!("nvf-server: screenshot {}: {e}", path.display()),
                    }
                })));
            } else if what == "close" {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                self.send(&what);
            }
        }
    }

    fn stats_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Server");
        ui.label(RichText::new(&self.state).color(if self.server.is_some() { Color32::LIGHT_GREEN } else { Color32::LIGHT_RED }));
        ui.add_space(6.0);
        let uptime = self.status.as_ref().and_then(|s| s["uptime"].as_f64()).map_or("n/a".into(), |u| {
            let u = u as u64;
            format!("{}:{:02}:{:02}", u / 3600, u / 60 % 60, u % 60)
        });
        let hour = self.status.as_ref().and_then(|s| s["hour"].as_f64()).map_or("n/a".into(), |h| format!("{:02}:{:02}", h as u32, ((h.fract()) * 60.0) as u32));
        let rows = [
            ("Uptime", uptime),
            ("Players", format!("{} / {}", self.players().len(), self.stat("max_players"))),
            ("Bots started", self.stat("bots")),
            ("NPCs in loaded cells", self.stat("npcs")),
            ("Script cells", self.stat("script_cells")),
            ("Frame", format!("{} ms", self.stat("frame_ms"))),
            ("Frames a second", self.stat("fps")),
            ("Game day", self.stat("days")),
            ("Game hour", hour),
            ("Memory", format!("{} MB", self.stat("memory_mb"))),
            ("Sent", format!("{} KB/s", self.stat("kbs_out"))),
            ("Received", format!("{} KB/s", self.stat("kbs_in"))),
            ("Drawn squares", self.stat("drawn_squares")),
            ("Physics cells", self.stat("physics_cells")),
            ("Start place running", self.stat("start_place_active")),
            ("Port", self.stat("port")),
            ("Predict", self.stat("predict")),
        ];
        egui::Grid::new("stats").num_columns(2).spacing([12.0, 4.0]).striped(true).show(ui, |ui| {
            for (k, v) in rows {
                ui.label(k);
                ui.label(RichText::new(v).monospace());
                ui.end_row();
            }
        });
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let running = self.server.is_some();
            if ui.add_enabled(!running, egui::Button::new("Start")).clicked() {
                self.start();
            }
            if ui.add_enabled(running && self.stopping.is_none(), egui::Button::new("Stop")).clicked() {
                self.stop();
            }
            if ui.add_enabled(running && self.stopping.is_none(), egui::Button::new("Restart")).on_hover_text("Keep the world, then start the server again: the players wait for it").clicked() {
                self.restart();
            }
            if ui.add_enabled(running, egui::Button::new("Save world")).on_hover_text("Keep the world in the database now").clicked() {
                self.send("save");
            }
            if ui.add_enabled(running, egui::Button::new("Suspects")).on_hover_text("Characters kept before whose progression the rules do not fit").clicked() {
                self.send("suspects");
            }
        });
        ui.add_space(6.0);
        let settings = self.settings_file();
        if ui.button("Open the settings").on_hover_text(settings.display().to_string()).clicked() {
            open(&settings);
        }
        if ui.button("Open the server's folder").clicked() {
            open(&server::home_of(&self.exe()));
        }
        ui.add_space(10.0);
        ui.separator();
        ui.heading("Quick commands");
        let enabled = self.server.is_some();
        ui.add_enabled_ui(enabled, |ui| {
            ui.horizontal(|ui| {
                ui.label("Bots");
                ui.add(egui::TextEdit::singleline(&mut self.bots).desired_width(40.0));
                if ui.button("Join").on_hover_text("Light network bots join (netbot.exe)").clicked() {
                    let n = self.bots.trim().to_string();
                    self.send(&format!("bots {n}"));
                }
                if ui.button("Stop bots").clicked() {
                    self.send("bots stop");
                }
            });
            ui.horizontal(|ui| {
                ui.label("Say");
                ui.add(egui::TextEdit::singleline(&mut self.say).desired_width(150.0));
                if ui.button("Send").clicked() {
                    let t = std::mem::take(&mut self.say);
                    self.send(&format!("say {t}"));
                }
            });
            let who = self.who();
            let to = who.clone().unwrap_or_else(|| "nobody".into());
            ui.label(RichText::new(format!("For player {to} (pick one in Players)")).small());
            ui.horizontal(|ui| {
                ui.label("Give");
                ui.add(egui::TextEdit::singleline(&mut self.give_item).desired_width(110.0).hint_text("item"));
                ui.add(egui::TextEdit::singleline(&mut self.give_count).desired_width(36.0));
                if ui.add_enabled(who.is_some(), egui::Button::new("Give")).clicked() {
                    let line = format!("give {to} {} {}", self.give_item.trim(), self.give_count.trim());
                    self.send(&line);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Spawn");
                ui.add(egui::TextEdit::singleline(&mut self.spawn_form).desired_width(110.0).hint_text("NPC, creature or item"));
                ui.add(egui::TextEdit::singleline(&mut self.spawn_count).desired_width(36.0));
                if ui.add_enabled(who.is_some(), egui::Button::new("Spawn")).clicked() {
                    let line = format!("spawn {} {} at {to}", self.spawn_form.trim(), self.spawn_count.trim());
                    self.send(&line);
                }
            });
        });
    }

    fn players_tab(&mut self, ui: &mut egui::Ui) {
        let players = self.players();
        if players.is_empty() {
            ui.label(if self.server.is_some() { "Nobody is on the server." } else { "The server is not running." });
            return;
        }
        egui::ScrollArea::vertical().id_salt("players").show(ui, |ui| {
            egui::Grid::new("players").num_columns(9).spacing([14.0, 6.0]).striped(true).show(ui, |ui| {
                for h in ["#", "Name", "Where", "Sent KB/s", "Received KB/s", "", "", "", ""] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                for p in &players {
                    let id = p["id"].as_u64().unwrap_or(0);
                    let picked = self.picked == Some(id);
                    if ui.selectable_label(picked, id.to_string()).clicked() {
                        self.picked = Some(id);
                    }
                    let name = p["name"].as_str().unwrap_or("?");
                    let lost = p["lost"].as_bool().unwrap_or(false);
                    ui.label(if lost { RichText::new(format!("{name} (lost)")).color(Color32::GRAY) } else { RichText::new(name) });
                    ui.label(p["place"].as_str().unwrap_or("nowhere yet"));
                    ui.label(p["kbs_out"].to_string());
                    ui.label(p["kbs_in"].to_string());
                    if ui.small_button("Pick").clicked() {
                        self.picked = Some(id);
                    }
                    if ui.small_button("Kick").clicked() {
                        self.send(&format!("kick {id}"));
                    }
                    // Admin for this run, and godmode for an admin (online-server.md §26.25).
                    let admin = p["admin"].as_bool().unwrap_or(false);
                    let god = p["god"].as_bool().unwrap_or(false);
                    if ui.selectable_label(admin, "Admin").on_hover_text("An admin for this run (admins in server.toml keeps one)").clicked() {
                        self.send(&format!("admin {id} {}", if admin { "off" } else { "on" }));
                    }
                    if ui.add_enabled(admin, egui::Button::selectable(god, "God")).on_hover_text("Godmode: no damage").clicked() {
                        self.send(&format!("god {id} {}", if god { "off" } else { "on" }));
                    }
                    ui.end_row();
                }
            });
        });
    }

    fn log_tab(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Filter");
            ui.add(egui::TextEdit::singleline(&mut self.filter).desired_width(260.0));
            ui.checkbox(&mut self.only_problems, "Warnings and errors only");
            if ui.button("Clear").clicked() {
                self.log.clear();
            }
        });
        let filter = self.filter.to_lowercase();
        let shown: Vec<&(String, String)> = self.log.iter().filter(|(lvl, t)| (!self.only_problems || lvl == "WARN" || lvl == "ERROR") && (filter.is_empty() || t.to_lowercase().contains(&filter))).collect();
        egui::ScrollArea::vertical().id_salt("log").stick_to_bottom(true).auto_shrink([false, false]).show_rows(ui, 16.0, shown.len(), |ui, range| {
            for (lvl, text) in &shown[range] {
                let c = match lvl.as_str() {
                    "ERROR" => Color32::from_rgb(240, 90, 90),
                    "WARN" => Color32::from_rgb(230, 190, 80),
                    _ => ui.visuals().text_color(),
                };
                ui.label(RichText::new(text.as_str()).monospace().color(c));
            }
        });
    }

    fn command_panel(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().id_salt("replies").max_height(150.0).stick_to_bottom(true).auto_shrink([false, true]).show(ui, |ui| {
            for r in &self.replies {
                let c = if r.starts_with('>') { Color32::LIGHT_BLUE } else if r.starts_with("error") { Color32::from_rgb(240, 90, 90) } else { ui.visuals().text_color() };
                ui.label(RichText::new(r).monospace().color(c));
            }
        });
        ui.horizontal(|ui| {
            let edit = ui.add(egui::TextEdit::singleline(&mut self.command).desired_width(ui.available_width() - 70.0).hint_text("a command (help lists them)"));
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if edit.has_focus() && !self.history.is_empty() {
                let (up, down) = ui.input(|i| (i.key_pressed(egui::Key::ArrowUp), i.key_pressed(egui::Key::ArrowDown)));
                if up || down {
                    let last = self.history.len() - 1;
                    let at = match (self.history_at, up) {
                        (None, true) => Some(last),
                        (Some(i), true) => Some(i.saturating_sub(1)),
                        (Some(i), false) if i < last => Some(i + 1),
                        _ => None,
                    };
                    self.history_at = at;
                    self.command = at.map(|i| self.history[i].clone()).unwrap_or_default();
                }
            }
            if ui.button("Send").clicked() || enter {
                let line = std::mem::take(&mut self.command);
                self.send(&line);
                edit.request_focus();
            }
        });
    }
}

/// Open a file or folder with the system's program for it.
fn open(path: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer").arg(path).spawn();
    #[cfg(not(windows))]
    let _ = std::process::Command::new("xdg-open").arg(path).spawn();
}

impl eframe::App for App {
    /// The server is looked after here, not in [`Self::ui`], which is never called while the
    /// window is minimized: a server that quit for a restart or an update (§26.169) would stay
    /// down until someone opened the window.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.test_aid(ctx);
        // Closing the window stops the server first.
        if ctx.input(|i| i.viewport().close_requested()) && self.server.is_some() && !self.closing {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing = true;
            self.stop();
        }
        if self.closing && self.server.is_none() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::left("stats").exact_size(300.0).resizable(false).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("left").show(ui, |ui| self.stats_panel(ui));
        });
        egui::Panel::bottom("commands").show(ui, |ui| {
            ui.add_space(4.0);
            self.command_panel(ui);
            ui.add_space(4.0);
        });
        egui::CentralPanel::default().show(ui, |ui| {
            let count = self.players().len();
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Players, format!("Players ({count})"));
                ui.selectable_value(&mut self.tab, Tab::Log, "Log");
            });
            ui.separator();
            match self.tab {
                Tab::Players => self.players_tab(ui),
                Tab::Log => self.log_tab(ui),
            }
        });
    }
}
