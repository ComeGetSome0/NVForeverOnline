//! NVForever Online's quest editor (docs/design/online-server.md §26.255): a window with a
//! form for each quest of the server's `quests` package. It writes the quest's own file,
//! which the server reads (its Lua the rules, its game what is said, §26.276), and the plugin
//! with the NPCs and items of the editor's own (`OnlineQuests.esp`), and says what is wrong before the
//! server would.
//!
//! The quests themselves, their files, their checks and their plugin are the `nvf-quests`
//! crate's, which the server has too. Here are the window (`app`, `form`, `windows`), the
//! diagram of a quest or a dialogue drawn as nodes (`canvas`, §26.266), the form of an NPC
//! of the editor's own (`npc`, §26.269) and of an item (`item`, §26.310), the game's world with the
//! points and the NPCs in it (`view`, §26.270) and
//! `remote`: a server reached by its address, whose quests are taken and published with the
//! author's own key (§26.264).
//!
//! Its settings are in `nvf-editor.toml` beside it. It reads the game's Data folder and
//! never writes there.
//!
//! `nvf-editor --write <package folder> <plugin> [en|ru]` writes the plugin of a package's
//! own NPCs and items without a window (exit code 1: what is wrong is told).
//!
//! Test aid: `NVF_EDITOR_TEST="<seconds>:<what>;…"`, each at its time after the window
//! opens: `shot <file.png>`, `quest <id>`, `open settings|export|import|pick`, `add [quest|dialogue|dungeon]`,
//! `npc <key>`, `npc new`, `item <id>`, `item new`, `node <id>`, `world [place]`, `site <id>`, `play`, `save`, `take`,
//! `publish`, `send [restart]`, `close`.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod canvas;
mod dungeon;
mod form;
mod item;
mod npc;
mod remote;
mod rules;
mod view;
mod windows;

use eframe::egui;
use nvf_quests::{check, folder, model, plugin};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const ICON: &[u8] = include_bytes!("../../nvf-launcher/assets/icon-64.png");

/// The folder the editor is in.
fn home() -> PathBuf {
    std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."))
}

/// `--write` (module notes).
fn write(args: &[String]) -> Result<(), String> {
    let [package, out, rest @ ..] = args else { return Err("nvf-editor --write <package folder> <plugin> [en|ru]".into()) };
    let folder = folder::Folder::read(folder::Place { package: package.into(), ..Default::default() });
    let lang = match rest.first() {
        Some(l) => model::Lang::from_code(l).ok_or_else(|| format!("no language {l:?}: en or ru"))?,
        None => folder.package.lang.unwrap_or(model::Lang::En),
    };
    let mut wrong = folder.problems.clone();
    wrong.extend(check::check(&folder.kept, &folder, lang, None).into_iter().filter(|p| p.error).map(|p| format!("{}: {}", p.quest.unwrap_or_default(), p.text.en)));
    if !wrong.is_empty() {
        return Err(wrong.join("\n"));
    }
    let bytes = plugin::write(&folder.kept, lang, &[])?.ok_or("no NPC and no item of the editor's own: these quests need no plugin")?;
    folder::put(Path::new(out), &bytes)?;
    println!("{out}: {} NPCs, {} items, {}", folder.kept.npcs.values().filter(|n| n.own()).count(), folder.kept.items.len(), lang.code());
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--write") {
        return match write(&args[1..]) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    let mut viewport = egui::ViewportBuilder::default().with_title("NVForever Quest Editor").with_inner_size([1440.0, 880.0]).with_min_inner_size([900.0, 560.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    match eframe::run_native("NVForever Quest Editor", options, Box::new(|_| Ok(Box::new(app::App::new(home()))))) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = std::fs::write(home().join("nvf-editor.log"), format!("The window could not open: {e}\r\n"));
            ExitCode::FAILURE
        }
    }
}
