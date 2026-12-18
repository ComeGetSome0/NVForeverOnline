//! NVForever online test build's launcher (docs/design/online-server.md §26.18): one small
//! window that keeps the build in its own folder the same as the server's and starts the
//! game there.
//!
//! - It remembers the server's address and the Fallout: New Vegas folder in
//!   `nvfo-launcher.ini` beside it.
//! - **Update and play** asks the server's HTTP port (the game's port + 1) for its build's
//!   list, fetches the files that differ beside the build and, once every one is here and
//!   checked, switches them in together (the first time: all of them, so a folder holding
//!   only the launcher becomes the build; module notes of `update`, §26.193), then starts
//!   `join.cmd <address>` with `FNV` set to the game's folder. **Check** only says what
//!   differs. **Roll back** puts the build the last update replaced in again.
//! - Only a build signed by the server's owner is taken (`trust`, §26.195): the launcher
//!   holds the owner's public key, and fetches nothing the owner's signature does not name.
//! - The player's own files are never touched: `home-*` folders, ads_sway.ini, server.toml,
//!   the launcher's settings.
//! - When the list holds a newer launcher, it replaces itself and starts again.
//! - `--update <address>` / `--check <address>` / `--rollback`: the same without a window,
//!   into `nvfo-launcher.log` (exit code 0 or 1).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod look;
#[allow(dead_code)]
mod trust;
mod update;

use eframe::egui::{self, Frame, Margin, RichText, Stroke};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver};
use update::Note;

const ICON: &[u8] = include_bytes!("../../nvf-launcher/assets/icon-64.png");
/// The NVForever Online logo on its own dark ground (the owner's, 2x the size it is drawn).
const LOGO: &[u8] = include_bytes!("../assets/logo-online.png");
const DEFAULT_GAME: &str = r"C:\Program Files (x86)\Steam\steamapps\common\Fallout New Vegas";

/// `nvfo-launcher --update <address>` (or `--check <address>`): no window, the work of
/// **Update** (or **Check**) on this folder, its lines in `nvfo-launcher.log` beside it; the
/// exit code is 0 when it went through, 1 when not (for scripts and the live check).
fn headless(apply: bool, address: String) -> std::process::ExitCode {
    let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."));
    let (tx, rx) = channel();
    let worker_dir = dir.clone();
    let worker = std::thread::spawn(move || update::run(worker_dir, address, apply, tx));
    let mut log = String::new();
    let mut ok = false;
    for n in rx {
        match n {
            Note::Line(l) => log.push_str(&format!("{l}\n")),
            Note::Progress(..) | Note::Notes(_) => {}
            Note::Checked { id, files, bytes } => {
                log.push_str(&format!("checked: the server's build {id}: {files} files to fetch ({})\n", update::megabytes(bytes)));
                ok = true;
            }
            Note::Done { id, fetched, relaunch } => {
                log.push_str(&format!("done: the server's build {id}, {fetched} files fetched{}\n", if relaunch { ", the launcher replaced" } else { "" }));
                ok = true;
            }
            Note::Failed(e) => log.push_str(&format!("failed: {e}\n")),
        }
    }
    let _ = worker.join();
    let _ = std::fs::write(dir.join("nvfo-launcher.log"), log);
    if ok {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

fn main() -> std::process::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.as_slice() == ["--rollback"] {
        let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."));
        let done = update::roll_back(&dir);
        let _ = std::fs::write(dir.join("nvfo-launcher.log"), match &done {
            Ok(n) => format!("rolled back: {n} files of the build before are in place\n"),
            Err(e) => format!("failed: {e}\n"),
        });
        return if done.is_ok() { std::process::ExitCode::SUCCESS } else { std::process::ExitCode::FAILURE };
    }
    if let [flag, address] = args.as_slice() {
        if flag == "--update" || flag == "--check" {
            return headless(flag == "--update", address.clone());
        }
    }
    match window() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(_) => std::process::ExitCode::FAILURE,
    }
}

fn window() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default().with_title("NVForever Online").with_inner_size([760.0, 720.0]).with_min_inner_size([620.0, 560.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        "NVForever Online",
        options,
        Box::new(|cc| {
            look::apply(&cc.egui_ctx);
            Ok(Box::new(App::new()))
        }),
    )
}

#[derive(PartialEq)]
enum After {
    Nothing,
    Play,
}

struct App {
    dir: PathBuf,
    server: String,
    game: String,
    log: Vec<String>,
    progress: Option<(u64, u64)>,
    work: Option<(Receiver<Note>, After)>,
    error: bool,
    /// The build in this folder (its build-id.txt).
    installed: Option<String>,
    /// What the server said last: its build, and whether this folder has it.
    servers: Option<(String, bool)>,
    /// The patch notes: this folder's, then the server's once it answered.
    notes: Option<String>,
    /// The log is shown (always after an error).
    details: bool,
    logo: Option<egui::TextureHandle>,
    /// The first frame's check of the server was started.
    asked: bool,
}

/// `key = value` lines.
fn read_settings(path: &Path) -> (String, String) {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut server = String::new();
    let mut game = String::new();
    for l in text.lines() {
        if let Some((k, v)) = l.split_once('=') {
            match k.trim() {
                "server" => server = v.trim().to_string(),
                "game" => game = v.trim().to_string(),
                _ => {}
            }
        }
    }
    (server, game)
}

fn game_ok(game: &str) -> bool {
    Path::new(game).join("Data").join("FalloutNV.esm").is_file()
}

impl App {
    fn new() -> App {
        let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."));
        // What a replaced launcher left.
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::fs::remove_file(exe.with_extension("exe.old"));
        }
        let (server, mut game) = read_settings(&dir.join(update::SETTINGS));
        if game.is_empty() && game_ok(DEFAULT_GAME) {
            game = DEFAULT_GAME.to_string();
        }
        let installed = std::fs::read_to_string(dir.join(update::BUILD_ID)).ok().map(|s| s.lines().next().unwrap_or("").trim().to_string());
        // An update that stopped midway (the computer went off): the build before it, whole.
        let recovered = update::recover(&dir);
        let installed = if matches!(recovered, Ok(Some(_))) { std::fs::read_to_string(dir.join(update::BUILD_ID)).ok().map(|s| s.lines().next().unwrap_or("").trim().to_string()) } else { installed };
        let mut log = vec![match installed {
            Some(id) => format!("build in this folder: {id}"),
            None => "no build in this folder yet: Update and play fetches it from the server".into(),
        }];
        let mut error = false;
        match recovered {
            Ok(Some(_)) => log.push("an update had stopped midway: the build before it is back".into()),
            Ok(None) => {}
            Err(e) => {
                log.push(e);
                error = true;
            }
        }
        let notes = std::fs::read_to_string(dir.join(update::NOTES)).ok().filter(|n| !n.trim().is_empty());
        let installed = std::fs::read_to_string(dir.join(update::BUILD_ID)).ok().map(|s| s.lines().next().unwrap_or("").trim().to_string());
        App { dir, server, game, log, progress: None, work: None, error, installed, servers: None, notes, details: false, logo: None, asked: false }
    }

    fn save_settings(&self) {
        let text = format!("# NVForever online launcher's settings\nserver = {}\ngame = {}\n", self.server.trim(), self.game.trim());
        let _ = std::fs::write(self.dir.join(update::SETTINGS), text);
    }

    fn start(&mut self, apply: bool, after: After) {
        self.save_settings();
        self.error = false;
        self.progress = None;
        let (tx, rx) = channel();
        let (dir, server) = (self.dir.clone(), self.server.trim().to_string());
        std::thread::spawn(move || update::run(dir, server, apply, tx));
        self.work = Some((rx, after));
    }

    fn play(&mut self) {
        let join = self.dir.join("join.cmd");
        if !join.is_file() {
            self.fail("join.cmd is not in this folder: press Update and play first".into());
            return;
        }
        let mut cmd = std::process::Command::new("cmd");
        cmd.arg("/C").arg(&join).arg(self.server.trim()).env("FNV", self.game.trim()).current_dir(&self.dir);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NEW_CONSOLE: u32 = 0x10;
            cmd.creation_flags(CREATE_NEW_CONSOLE);
        }
        match cmd.spawn() {
            Ok(_) => self.log.push("the game starts (its console is the game's log)".into()),
            Err(e) => self.fail(format!("join.cmd cannot be started: {e}")),
        }
    }

    fn fail(&mut self, msg: String) {
        self.log.push(msg);
        self.error = true;
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Some((rx, _)) = &self.work else { return };
        let mut finished = None;
        let mut notes = Vec::new();
        while let Ok(n) = rx.try_recv() {
            notes.push(n);
        }
        for n in notes {
            match n {
                Note::Line(l) => self.log.push(l),
                Note::Notes(n) => self.notes = Some(n).filter(|n| !n.trim().is_empty()),
                Note::Progress(a, b) => self.progress = Some((a, b)),
                Note::Checked { id, files, bytes } => {
                    self.servers = Some((id.clone(), files == 0));
                    self.log.push(if files == 0 { format!("up to date with the server's build {id}") } else { format!("the server's build {id}: {files} files to fetch ({})", update::megabytes(bytes)) });
                    finished = Some(false);
                }
                Note::Done { id, fetched, relaunch } => {
                    self.servers = Some((id.clone(), true));
                    self.installed = Some(id.clone());
                    self.log.push(if fetched == 0 { format!("up to date with the server's build {id}") } else { format!("updated to the server's build {id} ({fetched} files)") });
                    if relaunch {
                        self.log.push("the launcher was updated: it starts again".into());
                        if let Ok(exe) = std::env::current_exe() {
                            if std::process::Command::new(exe).current_dir(&self.dir).spawn().is_ok() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                        finished = Some(false);
                    } else {
                        finished = Some(true);
                    }
                }
                Note::Failed(e) => {
                    self.fail(e);
                    finished = Some(false);
                }
            }
        }
        if let Some(ok) = finished {
            let after = self.work.take().map(|(_, a)| a);
            self.progress = None;
            if ok && after == Some(After::Play) {
                self.play();
            }
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

impl App {
    fn header(&mut self, root: &mut egui::Ui) {
        let logo = self.logo.get_or_insert_with(|| {
            let image = match eframe::icon_data::from_png_bytes(LOGO) {
                Ok(i) => egui::ColorImage::from_rgba_unmultiplied([i.width as usize, i.height as usize], &i.rgba),
                Err(_) => egui::ColorImage::filled([1, 1], look::BG),
            };
            root.ctx().load_texture("logo", image, egui::TextureOptions::LINEAR)
        });
        let size = logo.size_vec2() * (104.0 / logo.size_vec2().y.max(1.0));
        let texture = egui::load::SizedTexture::new(logo.id(), size);
        egui::Panel::top("header").frame(Frame::new().fill(look::BG).inner_margin(Margin::symmetric(18, 10))).show(root, |ui| {
            ui.horizontal(|ui| {
                ui.add(egui::Image::from_texture(texture));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.with_layout(egui::Layout::top_down(egui::Align::Max), |ui| {
                            match &self.installed {
                                Some(id) => ui.label(RichText::new(format!("build {id}")).color(look::WEAK)),
                                None => ui.label(RichText::new("no build here yet").color(look::WEAK)),
                            };
                            match (&self.servers, self.error) {
                                (_, true) => chip(ui, "see the details below", look::BAD),
                                (Some((_, true)), _) => chip(ui, "up to date", look::GOOD),
                                (Some((id, false)), _) => chip(ui, &format!("update: build {id}"), look::AMBER),
                                (None, _) if self.work.is_some() => chip(ui, "asking the server…", look::WEAK),
                                (None, _) => {}
                            }
                        });
                    });
                });
            });
        });
    }

    fn details_panel(&mut self, root: &mut egui::Ui) {
        let open = self.details || self.error;
        egui::Panel::bottom("details").frame(Frame::new().fill(look::BG).inner_margin(Margin::symmetric(18, 8))).show(root, |ui| {
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new(if open { "Hide details" } else { "Details" }).color(look::WEAK)).frame(false)).clicked() {
                    self.details = !open;
                    self.error = false;
                }
                if !open {
                    if let Some(last) = self.log.last() {
                        ui.add(egui::Label::new(RichText::new(last).color(look::WEAK).small()).truncate());
                    }
                }
            });
            if open {
                Frame::new().fill(look::SUNK).corner_radius(4).stroke(Stroke::new(1.0, look::LINE)).inner_margin(Margin::same(8)).show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("log").max_height(120.0).stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let n = self.log.len();
                        for (i, l) in self.log.iter().enumerate() {
                            let t = RichText::new(l).monospace();
                            ui.label(if self.error && i + 1 == n { t.color(look::BAD) } else { t.color(look::WEAK) });
                        }
                    });
                });
                ui.label(RichText::new(format!("Folder: {}", self.dir.display())).color(look::WEAK).small());
            }
        });
    }

    fn controls(&mut self, root: &mut egui::Ui, busy: bool) {
        egui::Panel::bottom("controls").frame(Frame::new().fill(look::BG).inner_margin(Margin::symmetric(18, 6))).show(root, |ui| {
            card(ui, |ui| {
                egui::Grid::new("fields").num_columns(2).spacing([12.0, 8.0]).show(ui, |ui| {
                    ui.label(RichText::new("Server").color(look::WEAK));
                    ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.server).hint_text("IP or name, :port if not 47960").desired_width(f32::INFINITY));
                    ui.end_row();
                    ui.label(RichText::new("Fallout: New Vegas").color(look::WEAK));
                    ui.horizontal(|ui| {
                        #[cfg(windows)]
                        if ui.add_enabled(!busy, egui::Button::new("Browse…")).clicked() {
                            if let Some(d) = rfd::FileDialog::new().set_title("Your Fallout: New Vegas folder").pick_folder() {
                                self.game = d.display().to_string();
                                self.save_settings();
                            }
                        }
                        ui.add_enabled(!busy, egui::TextEdit::singleline(&mut self.game).hint_text("the folder with FalloutNV.exe").desired_width(f32::INFINITY));
                    });
                    ui.end_row();
                    ui.label("");
                    if game_ok(&self.game) {
                        ui.label(RichText::new("game found").color(look::GOOD).small());
                    } else {
                        ui.label(RichText::new("Data\\FalloutNV.esm is not in this folder").color(look::AMBER).small());
                    }
                    ui.end_row();
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let has_server = !self.server.trim().is_empty();
                let can_play = !busy && has_server && game_ok(&self.game);
                let play = egui::Button::new(RichText::new("Update and play").font(look::title(19.0)).color(look::ON_AMBER)).fill(if can_play { look::AMBER } else { look::AMBER_DIM }).min_size(egui::vec2(220.0, 44.0));
                let play = ui.add_enabled(can_play, play);
                if play.hovered() && can_play {
                    ui.painter().rect_stroke(play.rect, 4, Stroke::new(2.0, look::AMBER_HOVER), egui::StrokeKind::Outside);
                }
                if play.clicked() {
                    self.start(true, After::Play);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(!busy && update::can_roll_back(&self.dir), egui::Button::new("Roll back")).on_hover_text("Put back the build the last update replaced").clicked() {
                        self.error = false;
                        match update::roll_back(&self.dir) {
                            Ok(n) => {
                                self.installed = std::fs::read_to_string(self.dir.join(update::BUILD_ID)).ok().map(|s| s.lines().next().unwrap_or("").trim().to_string());
                                self.servers = None;
                                self.log.push(format!("rolled back to build {} ({n} files); Play without updating starts it", self.installed.clone().unwrap_or_default()));
                            }
                            Err(e) => self.fail(e),
                        }
                    }
                    if ui.add_enabled(!busy && game_ok(&self.game), egui::Button::new("Play without updating")).clicked() {
                        self.save_settings();
                        self.play();
                    }
                    if ui.add_enabled(!busy && has_server, egui::Button::new("Check")).clicked() {
                        self.start(false, After::Nothing);
                    }
                    if ui.add_enabled(!busy && has_server, egui::Button::new("Update")).clicked() {
                        self.start(true, After::Nothing);
                    }
                });
            });
            if let Some((a, b)) = self.progress {
                ui.add(egui::ProgressBar::new(if b == 0 { 1.0 } else { a as f32 / b as f32 }).fill(look::AMBER_DIM).text(format!("{} of {}", update::megabytes(a), update::megabytes(b))));
            } else if busy {
                ui.add(egui::ProgressBar::new(0.0).fill(look::AMBER_DIM).animate(true));
            }
        });
    }
}

/// A card of the page.
fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    Frame::new().fill(look::CARD).corner_radius(6).stroke(Stroke::new(1.0, look::LINE)).inner_margin(Margin::same(12)).show(ui, add).inner
}

/// A small framed word in the header.
fn chip(ui: &mut egui::Ui, words: &str, colour: egui::Color32) {
    Frame::new().stroke(Stroke::new(1.0, colour)).corner_radius(10).inner_margin(Margin::symmetric(10, 2)).show(ui, |ui| {
        ui.label(RichText::new(words).color(colour).small());
    });
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        // The server is asked once at the start (nothing is fetched but its patch notes).
        if !self.asked {
            self.asked = true;
            if self.work.is_none() && !self.server.trim().is_empty() {
                self.start(false, After::Nothing);
            }
        }
        self.poll(&ctx);
        if ctx.input(|i| i.viewport().close_requested()) {
            self.save_settings();
        }
        let busy = self.work.is_some();
        self.header(root);
        self.details_panel(root);
        self.controls(root, busy);
        egui::CentralPanel::default().frame(Frame::new().fill(look::BG).inner_margin(Margin::symmetric(18, 4))).show(root, |ui| {
            card(ui, |ui| {
                ui.label(RichText::new("PATCH NOTES").font(look::title(13.0)).color(look::WEAK));
                ui.add(egui::Separator::default().spacing(6.0));
                egui::ScrollArea::vertical().id_salt("notes").auto_shrink([false, false]).show(ui, |ui| match &self.notes {
                    Some(n) => look::notes(ui, n),
                    None => {
                        ui.label(RichText::new("No patch notes yet.").color(look::WEAK));
                        ui.label(RichText::new(format!("The server's owner writes them in {} in the build's folder.", update::NOTES)).color(look::WEAK).small());
                    }
                });
            });
        });
    }
}
