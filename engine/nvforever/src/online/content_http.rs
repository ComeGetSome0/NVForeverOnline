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
/// The test build the server hands out (module notes): its list's text, and SHA-256 → file.
type Build = (String, HashMap<String, PathBuf>);
static BUILD: OnceLock<RwLock<Build>> = OnceLock::new();
/// The file naming a test build, in the server's own folder: only such a folder is handed out.
pub const BUILD_ID: &str = "build-id.txt";
/// The most files a build may hold (a guard against a folder that is not a build).
const BUILD_MOST_FILES: usize = 20_000;

fn build() -> &'static RwLock<Build> {
    BUILD.get_or_init(Default::default)
}

/// A file of the build's folder (its path there, `/` between folders) the server never lists:
/// the players' own (`home-*` folders, ads_sway.ini, the server's settings `server.toml` and
/// the `server.ini` it was converted from with its backups, the launcher's settings) and
/// what is not the build (zips, half-fetched files, locks, logs).
pub fn build_keeps_out(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let first = lower.split('/').next().unwrap_or("");
    let top = !lower.contains('/');
    first.starts_with("home-")
        || (top && (matches!(lower.as_str(), "ads_sway.ini" | "server.toml" | "nvfo-launcher.ini") || lower.starts_with("server.ini")))
        || [".zip", ".part", ".lock", ".log", ".old", ".tmp", ".pdb"].iter().any(|e| lower.ends_with(e))
}

fn walk_build(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(root) else { continue };
        let rel: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
        let rel = rel.join("/");
        if ft.is_symlink() || build_keeps_out(&rel) {
            continue;
        }
        if ft.is_dir() {
            walk_build(root, &path, out)?;
        } else if ft.is_file() {
            out.push((rel, path));
            if out.len() > BUILD_MOST_FILES {
                return Err(format!("more than {BUILD_MOST_FILES} files: not a test build's folder"));
            }
        }
    }
    Ok(())
}

/// List the test build in `dir` (when it holds [`BUILD_ID`]) and hand it out: its name,
/// files and bytes; `None` when the folder is no build.
pub fn share_build(dir: &Path) -> Result<Option<(String, usize, u64)>, String> {
    let Ok(id) = std::fs::read_to_string(dir.join(BUILD_ID)) else { return Ok(None) };
    let id = id.lines().next().unwrap_or("").trim().to_string();
    let mut list = Vec::new();
    walk_build(dir, dir, &mut list)?;
    list.sort();
    let mut text = format!("nvf-build 1\nid {id}\n");
    let mut map = HashMap::new();
    let mut bytes = 0;
    for (rel, path) in list {
        let (size, sha) = super::plugins::hash_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        text.push_str(&format!("{sha} {size} {rel}\n"));
        bytes += size;
        map.insert(sha, path);
    }
    let n = map.len();
    if let Ok(mut b) = build().write() {
        *b = (text, map);
    }
    Ok(Some((id, n, bytes)))
}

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

    #[test]
    fn a_build_is_listed_without_the_players_own() {
        assert!(build_keeps_out("home-player/x.ini") && build_keeps_out("server.ini") && build_keeps_out("ads_sway.ini") && build_keeps_out("x.zip"));
        assert!(build_keeps_out("server.toml") && build_keeps_out("server.ini.bak") && !build_keeps_out("server/events.toml"));
        assert!(!build_keeps_out("nvforever.exe") && !build_keeps_out("server/server.ini") && !build_keeps_out("schemas/fnv/a.json"));
        let dir = std::env::temp_dir().join(format!("nvf-build-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(share_build(&dir), Ok(None));
        for (p, b) in [("build-id.txt", "abc123\n"), ("game.exe", "exe"), ("schemas/a.json", "{}"), ("home-player/save.txt", "mine"), ("server.ini", "mine")] {
            let f = dir.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b).unwrap();
        }
        let (id, n, bytes) = share_build(&dir).unwrap().unwrap();
        assert_eq!((id.as_str(), n, bytes), ("abc123", 3, 12));
        let text = build().read().unwrap().0.clone();
        assert!(text.starts_with("nvf-build 1\nid abc123\n"));
        assert!(text.contains(" 3 game.exe\n") && text.contains(" 2 schemas/a.json\n") && text.contains(" 7 build-id.txt\n"));
        assert!(!text.contains("home-player") && !text.contains("server.ini"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
