//! `nvfo-publish.exe`: puts the test build of its own folder on the online server, in a
//! console window (module notes in publish.rs; docs/design/online-server.md §26.168).
//! `nvfo-publish` reads the server and the key from `nvfo-publish.ini`;
//! `nvfo-publish <address> <key>` takes them from the command line. `--no-wait` ends
//! without waiting for Enter (for scripts). Exit code 0 when the server took the build.

#[allow(dead_code)]
mod update;
mod publish;

use std::path::PathBuf;

fn main() -> std::process::ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let wait = !args.iter().any(|a| a == "--no-wait");
    args.retain(|a| a != "--no-wait");
    let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(PathBuf::from)).unwrap_or_else(|| PathBuf::from("."));
    let r = publish::settings(&dir, &args).and_then(|(server, key)| {
        println!("NVForever: putting the build of {} on {server}", dir.display());
        publish::run(&dir, &server, &key, &mut |l| println!("{l}"))
    });
    let code = match r {
        Ok(text) => {
            println!("done: {text}");
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            println!("failed: {e}");
            std::process::ExitCode::FAILURE
        }
    };
    if wait {
        println!("press Enter to close");
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    code
}
