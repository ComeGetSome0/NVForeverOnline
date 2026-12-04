//! The server's files over HTTP (private fork, docs/design/online-server.md §26.17): the
//! bytes of what the server hands out (its packages' plugins, archives and loose files),
//! on a port of their own (the game's port + 1 by default, server.ini `http-port`), while
//! their list with their hashes goes over the game's link (`plugin_sync`).
//!
//! - **The server** answers `GET /files/<sha256>` for a file it hands out, and nothing
//!   else: never a file of the game's (`plugin_sync` keeps those out of the list), never a
//!   path. `Range: bytes=<from>-` resumes a fetch. Each connection is one request on a thread
//!   of its own, at most [`MOST_AT_ONCE`] at a time.
//! - **The client** ([`fetch`]) writes into `<blob>.part`, resumes one already there, and
//!   keeps the file only when its SHA-256 is the one the list gave.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

/// How an error begins when the server's HTTP port does not answer at all.
pub const NO_ANSWER: &str = "the server's files cannot be fetched over HTTP";
/// Connections answered at once.
pub const MOST_AT_ONCE: usize = 32;
/// How long a connection may wait between its bytes.
const IDLE: Duration = Duration::from_secs(20);

/// What the server hands out: SHA-256 → file.
static FILES: OnceLock<RwLock<HashMap<String, PathBuf>>> = OnceLock::new();
static OPEN: AtomicUsize = AtomicUsize::new(0);

fn files() -> &'static RwLock<HashMap<String, PathBuf>> {
    FILES.get_or_init(Default::default)
}

/// The files the server hands out (replacing the list).
pub fn set_files(list: HashMap<String, PathBuf>) {
    if let Ok(mut f) = files().write() {
        *f = list;
    }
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
    let (hash, from) = match parse_request(&head) {
        Ok(x) => x,
        Err(code) => return fail(&mut s, code),
    };
    let path = files().read().ok().and_then(|f| f.get(&hash).cloned());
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

/// Fetch the file of SHA-256 `sha256` and `size` bytes from `base` (`http://host:port`)
/// into `dest`, resuming `<dest>.part`; `got` counts its bytes as they come. Kept only with
/// that hash.
pub fn fetch(base: &str, sha256: &str, size: u64, dest: &Path, got: &Arc<AtomicU64>) -> Result<(), String> {
    let part = dest.with_extension("part");
    fnv_install::guard_write(&part, None).map_err(|e| e.to_string())?;
    if let Some(dir) = part.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let mut have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if have > size {
        have = 0;
    }
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_connect(Some(Duration::from_secs(5))).timeout_recv_body(Some(Duration::from_secs(30))).http_status_as_error(false).build().into();
    let mut req = agent.get(&format!("{base}/files/{sha256}"));
    if have > 0 {
        req = req.header("Range", &format!("bytes={have}-"));
    }
    let resp = req.call().map_err(|e| format!("{NO_ANSWER}: {e}"))?;
    let status = resp.status().as_u16();
    let resumed = match status {
        206 if have > 0 => true,
        200 => false,
        s => return Err(format!("the server answered {s} for a file")),
    };
    let mut out = std::fs::OpenOptions::new().create(true).write(true).append(resumed).truncate(!resumed).open(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let start = if resumed { have } else { 0 };
    got.store(start, Ordering::Relaxed);
    let mut body = resp.into_body().into_with_config().limit(size.saturating_sub(start).saturating_add(1)).reader();
    let mut buf = vec![0u8; 1 << 16];
    let mut n_total = start;
    loop {
        let n = body.read(&mut buf).map_err(|e| format!("a file stopped coming: {e}"))?;
        if n == 0 {
            break;
        }
        n_total += n as u64;
        if n_total > size {
            return Err("the server sent more bytes than the file has".into());
        }
        out.write_all(&buf[..n]).map_err(|e| format!("{}: {e}", part.display()))?;
        got.store(n_total, Ordering::Relaxed);
    }
    out.flush().map_err(|e| e.to_string())?;
    drop(out);
    if n_total != size {
        return Err(format!("{n_total} bytes of {size} came: try again to go on"));
    }
    let (_, h) = super::plugins::hash_file(&part).map_err(|e| e.to_string())?;
    if !h.eq_ignore_ascii_case(sha256) {
        let _ = std::fs::remove_file(&part);
        return Err("a fetched file is not the server's (its SHA-256 differs): thrown away".into());
    }
    std::fs::rename(&part, dest).map_err(|e| format!("{}: {e}", dest.display()))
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

    #[test]
    fn a_file_is_fetched_resumed_and_checked() {
        let dir = std::env::temp_dir().join(format!("nvf-http-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bytes: Vec<u8> = (0..300_000u32).map(|i| (i * 13) as u8).collect();
        let src = dir.join("src.bsa");
        std::fs::write(&src, &bytes).unwrap();
        let sha = fnv_util::sha256::hex(&bytes);
        set_files(HashMap::from([(sha.clone(), src)]));
        let port = {
            let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port()
        };
        start(port).unwrap();
        let base = format!("http://127.0.0.1:{port}");
        let dest = dir.join("blob");
        // Half of it there already: resumed.
        std::fs::write(dest.with_extension("part"), &bytes[..120_000]).unwrap();
        let got = Arc::new(AtomicU64::new(0));
        fetch(&base, &sha, bytes.len() as u64, &dest, &got).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), bytes);
        assert_eq!(got.load(Ordering::Relaxed), bytes.len() as u64);
        // A wrong start is thrown away.
        let other = dir.join("blob2");
        std::fs::write(other.with_extension("part"), vec![0u8; 1000]).unwrap();
        assert!(fetch(&base, &sha, bytes.len() as u64, &other, &got).unwrap_err().contains("SHA-256"));
        assert!(!other.exists() && !other.with_extension("part").exists());
        // Not handed out: refused.
        assert!(fetch(&base, &"cd".repeat(32), 10, &dir.join("blob3"), &got).unwrap_err().contains("404"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
