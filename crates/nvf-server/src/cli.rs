//! `nvf-server-cli`: the online server run from a console, for a computer where the server
//! window cannot open (a rented server with no graphics card; docs/design/online-server.md
//! §26.186). It does what the window does without drawing anything:
//!
//! - starts `nvforever.exe` beside it as an online server with `server\server.toml` beside
//!   it (the older `server.toml` beside it when there is none there, or the file named on
//!   its command line), with the same home (`home-server`);
//! - prints the server's log and the answers to its commands; a line typed here is sent to
//!   the server as a command (`help` lists them; `stop` ends the server and this program);
//! - before each start puts a new build in place (`update`, §26.169: the database and the
//!   old files copied to `backups\`), and puts the old one back when the new one ends
//!   before its first status line or sends none in `update::TRIAL`;
//! - starts the server again after `restart` (exit code [`RESTART_EXIT`]) and after it ended
//!   by itself with another code than 0, at most [`CRASHES_MOST`] times in [`CRASHES_IN`].
//!
//! Ctrl+C ends the server at once, without keeping the world first: type `stop` instead.

mod server;
mod update;

use server::{Line, Server};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::mpsc::{channel, TryRecvError};
use std::time::{Duration, Instant};

/// The exit code of a server that quits to start again (engine/nvforever's
/// `online::server::admin::RESTART_EXIT`).
const RESTART_EXIT: i32 = 75;
/// A server that ended by itself is started again at most this many times…
const CRASHES_MOST: usize = 5;
/// …in this long; more often than that, this program ends with its exit code.
const CRASHES_IN: Duration = Duration::from_secs(600);

/// The settings file when the command line names none (as the window's `default_config`).
fn default_config(dir: &Path) -> PathBuf {
    let folder = dir.join("server").join("server.toml");
    let older = dir.join("server.toml");
    if folder.is_file() || !(older.is_file() || older.with_extension("ini").is_file()) {
        folder
    } else {
        older
    }
}

/// Whether a server that ended by itself with `code` is started again: not after a clean
/// end, and not when it already ended [`CRASHES_MOST`] times in [`CRASHES_IN`] (`recent`:
/// how long ago each of those was).
fn starts_again(code: Option<i32>, recent: &[Duration]) -> bool {
    code != Some(0) && recent.iter().filter(|d| **d <= CRASHES_IN).count() < CRASHES_MOST
}

/// The text of a log line that is the server's own copy of an answer (`admin: <text>`,
/// engine/nvforever's `online::server::admin`; a command's echo `admin: > ...` is not one).
fn admin_said(log: &str) -> Option<&str> {
    let (_, said) = log.split_once("::admin: admin: ")?;
    (!said.starts_with("> ")).then_some(said)
}

/// An answer comes twice, as its answer line and as the log's copy of it, on two pipes
/// in no set order: the console shows the first of the two.
#[derive(Default)]
struct Once {
    replies: Vec<String>,
    logs: Vec<String>,
}

impl Once {
    /// Whether to show this text, an answer line (`reply`) or the log's copy of one: not
    /// when the other of the pair was shown already.
    fn shown(&mut self, text: &str, reply: bool) -> bool {
        let (mine, other) = if reply { (&mut self.replies, &mut self.logs) } else { (&mut self.logs, &mut self.replies) };
        if let Some(k) = other.iter().position(|t| t == text) {
            other.remove(k);
            return false;
        }
        mine.push(text.to_string());
        if mine.len() > 256 {
            mine.remove(0);
        }
        true
    }
}

fn main() -> ExitCode {
    let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."));
    let config = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| default_config(&dir));
    let exe = dir.join(if cfg!(windows) { "nvforever.exe" } else { "nvforever" });
    if !config.is_file() && !config.with_extension("ini").is_file() {
        println!("-- no settings file at {}", config.display());
        return ExitCode::FAILURE;
    }
    // The lines typed here, for the server.
    let (tx, typed) = channel::<String>();
    std::thread::spawn(move || {
        let mut line = String::new();
        while matches!(std::io::stdin().read_line(&mut line), Ok(n) if n > 0) {
            if tx.send(std::mem::take(&mut line)).is_err() {
                break;
            }
        }
    });
    let mut crashes: Vec<Instant> = Vec::new();
    loop {
        // A new build the server took: put in place before it starts.
        let mut trial = match update::apply(&dir) {
            Ok(Some(a)) => {
                println!("-- update: build {} put in place over {} ({} files put, {} removed; the old ones and the database in {})", a.id, a.from, a.put, a.removed, a.backup.display());
                Some((Instant::now(), a))
            }
            Ok(None) => None,
            Err(e) => {
                println!("-- update: {e}");
                None
            }
        };
        let mut server = match Server::start(&exe, &config, false) {
            Ok(s) => s,
            Err(e) => {
                println!("-- {e}");
                return ExitCode::FAILURE;
            }
        };
        println!("-- server started with {} (type help for its commands, stop to end it)", config.display());
        let mut input_open = true;
        let mut once = Once::default();
        // How this run ended: its exit code, or why a new build is undone.
        let (code, failed) = loop {
            let ended = server.ended();
            for l in server.lines.try_iter().take(2000) {
                match l {
                    Line::Reply(r) => {
                        if once.shown(&r, true) {
                            println!("{r}");
                        }
                    }
                    Line::Log { text, .. } => {
                        if admin_said(&text).is_none_or(|said| once.shown(said, false)) {
                            println!("{text}");
                        }
                    }
                    Line::Status(_) => {
                        if let Some((_, a)) = trial.take() {
                            println!("-- update: build {} runs", a.id);
                        }
                    }
                }
            }
            if let Some(code) = ended {
                let why = trial.is_some().then(|| format!("it ended (exit code {})", code.map_or("none".into(), |c| c.to_string())));
                break (code, why);
            }
            if trial.as_ref().is_some_and(|(at, _)| at.elapsed() > update::TRIAL) {
                server.kill();
                break (None, Some(format!("it said nothing for {} s", update::TRIAL.as_secs())));
            }
            while input_open {
                match typed.try_recv() {
                    Ok(line) if !line.trim().is_empty() => {
                        if let Err(e) = server.send(line.trim()) {
                            println!("-- {e}");
                        }
                    }
                    Ok(_) => {}
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => input_open = false,
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        println!("-- server stopped (exit code {})", code.map_or("none".into(), |c| c.to_string()));
        if let (Some(why), Some((_, a))) = (failed, trial) {
            match update::rollback(&dir, &a) {
                Ok(()) => println!("-- update: build {} did not start ({why}): build {} and its database are back", a.id, a.from),
                Err(e) => {
                    println!("-- update: build {} did not start ({why}), and putting {} back failed: {e} (the backup: {})", a.id, a.from, a.backup.display());
                    return ExitCode::FAILURE;
                }
            }
            println!("-- the server starts again");
            continue;
        }
        if code == Some(RESTART_EXIT) {
            println!("-- the server starts again");
            continue;
        }
        let recent: Vec<Duration> = crashes.iter().map(Instant::elapsed).collect();
        if starts_again(code, &recent) {
            crashes.push(Instant::now());
            println!("-- the server ended by itself: it starts again ({} of {CRASHES_MOST} times in {} min)", recent.iter().filter(|d| **d <= CRASHES_IN).count() + 1, CRASHES_IN.as_secs() / 60);
            continue;
        }
        return match code {
            Some(0) => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_ended_by_itself_starts_again_a_few_times() {
        let s = Duration::from_secs;
        assert!(!starts_again(Some(0), &[]), "stop ends it");
        assert!(starts_again(Some(1), &[]) && starts_again(None, &[s(5), s(700), s(900)]));
        assert!(!starts_again(Some(1), &[s(1), s(2), s(3), s(4), s(5)]));
        assert!(starts_again(Some(1), &[s(1), s(2), s(3), s(4), s(601)]));
    }

    #[test]
    fn an_answer_is_shown_once_whichever_copy_comes_first() {
        let log = "2026-12-18T21:19:08.734863Z  INFO nvforever::online::server::admin: admin: nobody is on the server";
        assert_eq!(admin_said(log), Some("nobody is on the server"));
        assert_eq!(admin_said("2026-12-18T21:19:08Z  INFO nvforever::online::server::admin: admin: > players"), None, "a command's echo");
        assert_eq!(admin_said("2026-12-18T21:19:08Z  INFO nvforever::sky: sky: 17:08"), None);
        let mut o = Once::default();
        assert!(o.shown("a", true) && !o.shown("a", false), "the answer, then its copy");
        assert!(o.shown("b", false) && !o.shown("b", true), "the copy first");
        assert!(o.shown("a", true) && o.shown("a", true), "the same answer twice is two answers");
        assert!(!o.shown("a", false) && !o.shown("a", false) && o.shown("a", false));
    }
}
