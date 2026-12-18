//! The server's process: started from the settings file, its output read line by line on
//! threads of its own, its commands written to its standard input (the server's side:
//! engine/nvforever/src/online/admin.rs).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};

/// The prefixes of the server's answer and status lines (`online::admin`).
pub const REPLY: &str = "NVF-REPLY ";
pub const STATUS: &str = "NVF-STATUS ";

/// What a line of the server's output is.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    /// An answer to a command.
    Reply(String),
    /// Its status, as JSON.
    Status(serde_json::Value),
    /// A log line: its level (`ERROR`, `WARN`, `INFO`… or empty) and its text.
    Log { level: String, text: String },
}

/// The text with the terminal's colour codes taken out.
pub fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// One line of the server's output, read.
pub fn read_line(raw: &str) -> Line {
    let s = plain(raw.trim_end());
    if let Some(r) = s.strip_prefix(REPLY) {
        return Line::Reply(r.to_string());
    }
    if let Some(j) = s.strip_prefix(STATUS) {
        if let Ok(v) = serde_json::from_str(j) {
            return Line::Status(v);
        }
    }
    let level = ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"].iter().find(|l| s.split_whitespace().nth(1) == Some(**l)).map_or(String::new(), |l| l.to_string());
    Line::Log { level, text: s }
}

/// A running server.
pub struct Server {
    child: Child,
    stdin: Option<ChildStdin>,
    pub lines: Receiver<Line>,
}

/// Where the server keeps its home (characters, the database, logs): `home-server` beside
/// the game `exe`, as `start-server.cmd` has it (the settings file may lie in `server\`,
/// §26.166).
pub fn home_of(exe: &Path) -> PathBuf {
    exe.parent().unwrap_or(Path::new(".")).join("home-server")
}

impl Server {
    /// Start `exe` as a server with the settings file `config`. `hidden`: with no console
    /// window of its own (the window's); else it shares its starter's console, so Ctrl+C
    /// there ends both (`nvf-server-cli`).
    pub fn start(exe: &Path, config: &Path, hidden: bool) -> Result<Server, String> {
        let home = home_of(exe);
        std::fs::create_dir_all(home.join("mods")).map_err(|e| format!("{}: {e}", home.display()))?;
        let mut cmd = Command::new(exe);
        cmd.args(["--play", "--server", "--server-config"]).arg(config).env("NVFOREVER_HOME", &home).env("NVF_REPORTS", "0").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        if let Some(dir) = exe.parent() {
            cmd.current_dir(dir);
        }
        #[cfg(not(windows))]
        let _ = hidden;
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // No console window of its own: its output comes here.
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            if hidden {
                cmd.creation_flags(CREATE_NO_WINDOW);
            }
        }
        let mut child = cmd.spawn().map_err(|e| format!("{} did not start: {e}", exe.display()))?;
        let (tx, rx) = channel();
        let out = child.stdout.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>);
        let err = child.stderr.take().map(|o| Box::new(o) as Box<dyn std::io::Read + Send>);
        for stream in [out, err].into_iter().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut r = BufReader::new(stream);
                let mut buf = Vec::new();
                while matches!(r.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
                    let line = String::from_utf8_lossy(&buf).into_owned();
                    buf.clear();
                    if tx.send(read_line(&line)).is_err() {
                        break;
                    }
                }
            });
        }
        let stdin = child.stdin.take();
        Ok(Server { child, stdin, lines: rx })
    }

    /// Send a command line.
    pub fn send(&mut self, line: &str) -> Result<(), String> {
        let stdin = self.stdin.as_mut().ok_or("the server's input is closed")?;
        writeln!(stdin, "{line}").and_then(|_| stdin.flush()).map_err(|e| format!("the server did not take it: {e}"))
    }

    /// Its exit code once it has ended.
    pub fn ended(&mut self) -> Option<Option<i32>> {
        self.child.try_wait().ok().flatten().map(|s| s.code())
    }

    /// End it at once.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_servers_lines_are_read_by_their_prefix_and_level() {
        assert_eq!(read_line("NVF-REPLY gave 1 x Stimpak\n"), Line::Reply("gave 1 x Stimpak".into()));
        assert!(matches!(read_line("NVF-STATUS {\"uptime\":3}"), Line::Status(v) if v["uptime"] == 3));
        let Line::Log { level, text } = read_line("\u{1b}[2m2026-11-30T10:00:00Z\u{1b}[0m \u{1b}[33m WARN\u{1b}[0m trade: refused") else { panic!() };
        assert_eq!((level.as_str(), text.as_str()), ("WARN", "2026-11-30T10:00:00Z  WARN trade: refused"));
    }
}
