//! The player's game's side of [`crate::online::content_http`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.155). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::content_http::*;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// How an error begins when the server's HTTP port does not answer at all.
pub const NO_ANSWER: &str = "the server's files cannot be fetched over HTTP";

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
