//! The record of what connected agents do with the MCP servers. `serve_stdio` opens one log per server process; `serve` records nothing, so tests and embedders stay silent.
//!
//! - Folder: `CASCADE_MCP_ACTIVITY`, or `~/.cascade/mcp-activity`. Setting the variable to an empty value turns recording off.
//! - File name: `<server>-<milliseconds>-<process id>.jsonl`, one JSON object per line with `event` and `at` (milliseconds since 1970).
//!   - `start`: `server`, `version`, `cwd`.
//!   - `agent`: `name` and `version` from the client's `initialize` request.
//!   - `call`: `tool`, `arguments` (first 600 bytes), `ok`, `ms`. Tool results are not stored.
//! - A `.lock` file beside the log stays exclusively locked while the server runs; `running` tests it.
//! - Logs older than seven days whose server has stopped are removed when the next server starts.
//! - On Unix the log is readable only by its owner.

use serde_json::{Value, json};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const KEPT: Duration = Duration::from_secs(7 * 24 * 3600);
const SHOWN: usize = 600;

pub fn folder() -> Option<PathBuf> {
    if let Some(set) = std::env::var_os("CASCADE_MCP_ACTIVITY") {
        return (!set.is_empty()).then(|| PathBuf::from(set));
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".cascade").join("mcp-activity"))
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub fn running(log: &Path) -> bool {
    File::open(log.with_extension("lock")).is_ok_and(|f| f.try_lock().is_err())
}

pub struct Activity {
    log: File,
    _held: File,
}

impl Activity {
    pub fn open(server: &str, version: &str) -> Option<Self> {
        Self::open_in(&folder()?, server, version)
    }

    pub fn open_in(folder: &Path, server: &str, version: &str) -> Option<Self> {
        std::fs::create_dir_all(folder).ok()?;
        prune(folder);
        let path = folder.join(format!("{server}-{}-{}.jsonl", now(), std::process::id()));
        let held = File::create(path.with_extension("lock")).ok()?;
        held.lock().ok()?;
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut this = Self { log: options.open(path).ok()?, _held: held };
        let cwd = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default();
        this.write(json!({ "event": "start", "server": server, "version": version, "cwd": cwd }));
        Some(this)
    }

    pub fn agent(&mut self, client: &Value) {
        self.write(json!({ "event": "agent", "name": client["name"].as_str().unwrap_or(""), "version": client["version"].as_str().unwrap_or("") }));
    }

    pub fn call(&mut self, tool: &str, arguments: &str, ok: bool, took: Duration) {
        let mut cut = arguments.len().min(SHOWN);
        while !arguments.is_char_boundary(cut) {
            cut -= 1;
        }
        self.write(json!({ "event": "call", "tool": tool, "arguments": &arguments[..cut], "ok": ok, "ms": took.as_millis() as u64 }));
    }

    fn write(&mut self, mut line: Value) {
        line["at"] = now().into();
        let _ = self.log.write_all(format!("{line}\n").as_bytes());
    }
}

fn prune(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| m.elapsed().ok())
            .is_some_and(|age| age > KEPT);
        if old && path.extension().is_some_and(|e| e == "jsonl") && !running(&path) {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_file(path.with_extension("lock"));
        }
    }
}
