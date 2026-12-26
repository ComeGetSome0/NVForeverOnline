//! The server's files over HTTP (private fork, docs/design/online-server.md §26.17): the
//! bytes of what the server hands out (its packages' plugins, archives and loose files),
//! on a port of their own (the game's port + 1 by default, server.toml `http-port`), while
//! their list with their hashes goes over the game's link (`plugin_sync`).
//!
//! - **The server** answers `GET /files/<sha256>` for a file it hands out, and nothing
//!   else: never a file of the game's (`plugin_sync` keeps those out of the list), never a
//!   path. `Range: bytes=<from>-` resumes a fetch. Each connection is one request on a thread
//!   of its own, at most [`MOST_AT_ONCE`] at a time.
//! - **The test build** (§26.18): when the server's own folder holds `build-id.txt`, the
//!   server also lists that folder's files at `GET /build/manifest` (text: `nvf-build 1`,
//!   `id <the build's name>`, then `<sha256> <size> <path>` a line) and hands each out at
//!   `GET /files/<sha256>`, for the online launcher (crates/nvf-online-launcher). The
//!   players' own files are never listed ([`build_keeps_out`]).
//! - **The public status** (§26.168): `GET /status` answers the server's state for anyone
//!   (the Discord bot `nvf-discord`, a web page): the players online and their names, the
//!   cap, the uptime and the game's clock, as JSON. Admin's own `NVF-STATUS` fields
//!   (places, traffic, roles) are never in it, nor a player an admin hid (`/hide`). The
//!   admin's status step sets it each second ([`set_status`]); 503 until the first one.
//! - **The client** ([`fetch`]) writes into `<blob>.part`, resumes one already there, and
//!   keeps the file only when its SHA-256 is the one the list gave.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{OnceLock, RwLock};
use std::time::Duration;
/// Connections answered at once.
pub const MOST_AT_ONCE: usize = 32;
/// How long a connection may wait between its bytes.
const IDLE: Duration = Duration::from_secs(20);

/// What the server hands out: SHA-256 → file.
static FILES: OnceLock<RwLock<HashMap<String, PathBuf>>> = OnceLock::new();
static OPEN: AtomicUsize = AtomicUsize::new(0);
/// The test build the server hands out (module notes): its list's text, and SHA-256 → file.
type Build = (String, HashMap<String, PathBuf>);
static BUILD: OnceLock<RwLock<Build>> = OnceLock::new();

/// The public status's JSON (module notes), empty until the server's first status.
static STATUS: OnceLock<RwLock<String>> = OnceLock::new();

/// The public status the server answers at `GET /status` from now on (module notes).
pub(crate) fn set_status(json: String) {
    if let Ok(mut s) = STATUS.get_or_init(Default::default).write() {
        *s = json;
    }
}

pub(crate) fn build() -> &'static RwLock<Build> {
    BUILD.get_or_init(Default::default)
}

pub(crate) fn files() -> &'static RwLock<HashMap<String, PathBuf>> {
    FILES.get_or_init(Default::default)
}

/// A request's target and the first byte asked for: `GET /files/<64 hex>` only.
fn parse_request(head: &str) -> Result<(String, u64), u16> {
    let mut lines = head.lines();
    let first = lines.next().unwrap_or("");
    let mut parts = first.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    if method != "GET" {
        return Err(405);
    }
    let hash = target.strip_prefix("/files/").filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())).ok_or(404u16)?;
    let mut from = 0;
    for l in lines {
        if let Some((k, v)) = l.split_once(':') {
            if k.trim().eq_ignore_ascii_case("range") {
                let v = v.trim();
                let n = v.strip_prefix("bytes=").and_then(|r| r.strip_suffix('-')).and_then(|n| n.parse::<u64>().ok()).ok_or(416u16)?;
                from = n;
            }
        }
    }
    Ok((hash.to_ascii_lowercase(), from))
}

fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        206 => "206 Partial Content",
        404 => "404 Not Found",
        405 => "405 Method Not Allowed",
        416 => "416 Range Not Satisfiable",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

fn answer(mut s: TcpStream) -> std::io::Result<()> {
    s.set_read_timeout(Some(IDLE))?;
    s.set_write_timeout(Some(IDLE))?;
    let mut head = String::new();
    let mut r = BufReader::new(s.try_clone()?);
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        head.push_str(&line);
        if head.len() > 8192 {
            break;
        }
    }
    let fail = |s: &mut TcpStream, code: u16| write!(s, "HTTP/1.1 {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", status_line(code));
    let target = head.lines().next().and_then(|l| l.strip_prefix("GET ")).and_then(|l| l.split_whitespace().next()).unwrap_or("");
    if target == "/status" || target.starts_with("/status?") {
        let text = STATUS.get().and_then(|s| s.read().ok().map(|s| s.clone())).unwrap_or_default();
        if text.is_empty() {
            return fail(&mut s, 503);
        }
        // Any page may read it (a site showing who is online), and never from a cache.
        write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: application/json; charset=utf-8\r\nAccess-Control-Allow-Origin: *\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{text}", text.len())?;
        return s.flush();
    }
    // A new build from the server's owner (§26.169): the server's own requests.
    if head.lines().next().and_then(|l| l.split_whitespace().nth(1)).is_some_and(|t| t.starts_with("/update/")) {
        return crate::online::server::update::answer(&head, &mut r, &mut s);
    }
    // Quests from their authors' editors (§26.264): the server's own requests too.
    if head.lines().next().and_then(|l| l.split_whitespace().nth(1)).is_some_and(|t| t.starts_with("/quests/")) {
        return crate::online::server::quests::answer(&head, &mut r, &mut s);
    }
    if head.lines().next().is_some_and(|l| l.split_whitespace().take(2).eq(["GET", "/build/manifest"])) {
        let text = build().read().map(|b| b.0.clone()).unwrap_or_default();
        if text.is_empty() {
            return fail(&mut s, 404);
        }
        write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain; charset=utf-8\r\nConnection: close\r\n\r\n{text}", text.len())?;
        return s.flush();
    }
    let (hash, from) = match parse_request(&head) {
        Ok(x) => x,
        Err(code) => return fail(&mut s, code),
    };
    let path = files().read().ok().and_then(|f| f.get(&hash).cloned()).or_else(|| build().read().ok().and_then(|b| b.1.get(&hash).cloned()));
    let Some(path) = path else { return fail(&mut s, 404) };
    let mut f = std::fs::File::open(&path)?;
    let size = f.metadata()?.len();
    if from > size {
        return fail(&mut s, 416);
    }
    if from > 0 {
        use std::io::Seek;
        f.seek(std::io::SeekFrom::Start(from))?;
        write!(s, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{size}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n", size - from, size.saturating_sub(1))?;
    } else {
        write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n")?;
    }
    std::io::copy(&mut f.take(size - from), &mut s)?;
    s.flush()
}

/// Serve the files on `port` (all addresses), on threads of their own; the error when the
/// port cannot be had.
pub fn start(port: u16) -> std::io::Result<()> {
    let listener = TcpListener::bind(("0.0.0.0", port))?;
    std::thread::Builder::new().name("content-http".into()).spawn(move || {
        for s in listener.incoming().flatten() {
            if OPEN.load(Ordering::Relaxed) >= MOST_AT_ONCE {
                let mut s = s;
                let _ = write!(s, "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nRetry-After: 2\r\nConnection: close\r\n\r\n");
                continue;
            }
            OPEN.fetch_add(1, Ordering::Relaxed);
            let _ = std::thread::Builder::new().name("content-http-conn".into()).spawn(move || {
                let _ = answer(s);
                OPEN.fetch_sub(1, Ordering::Relaxed);
            });
        }
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_files_hash_is_asked_for() {
        let h = "ab".repeat(32);
        assert_eq!(parse_request(&format!("GET /files/{h} HTTP/1.1\r\nHost: x\r\n")), Ok((h.clone(), 0)));
        assert_eq!(parse_request(&format!("GET /files/{h} HTTP/1.1\r\nrange: bytes=100-\r\n")), Ok((h.clone(), 100)));
        assert_eq!(parse_request(&format!("GET /files/{h} HTTP/1.1\r\nRange: bytes=1-5\r\n")), Err(416));
        assert_eq!(parse_request("GET /files/../../x HTTP/1.1\r\n"), Err(404));
        assert_eq!(parse_request("GET /etc/passwd HTTP/1.1\r\n"), Err(404));
        assert_eq!(parse_request(&format!("POST /files/{h} HTTP/1.1\r\n")), Err(405));
    }
}
