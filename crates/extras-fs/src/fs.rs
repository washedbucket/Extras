//! Files and folders: the data folder, atomic writes that keep the previous version, and a small cache of parsed
//! files that notices when a file changes on disk.

use anyhow::{Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

type Stamp = Option<(std::time::SystemTime, u64)>;

pub struct FileMemo<T> {
    slots: std::sync::Mutex<Vec<(PathBuf, Stamp, T)>>,
}

impl<T: Clone> FileMemo<T> {
    pub const fn new() -> Self {
        Self { slots: std::sync::Mutex::new(Vec::new()) }
    }

    pub fn get(&self, path: &Path, load: impl FnOnce() -> T) -> T {
        let stamp: Stamp = fs::metadata(path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
        {
            let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, _, value)) = slots.iter().find(|(p, s, _)| p == path && *s == stamp && stamp.is_some()) {
                return value.clone();
            }
        }
        let value = load();
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.retain(|(p, _, _)| p != path);
        if slots.len() >= 8 {
            slots.remove(0);
        }
        slots.push((path.to_path_buf(), stamp, value.clone()));
        value
    }

    pub fn forget(&self, path: &Path) {
        self.slots.lock().unwrap_or_else(|e| e.into_inner()).retain(|(p, _, _)| p != path);
    }
}

impl<T: Clone> Default for FileMemo<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// The user's home folder: `HOME` on Unix-like systems, `USERPROFILE` on Windows.
pub fn home_dir() -> Option<PathBuf> {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(key).filter(|h| !h.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The platform's per-application data folder for `organization` and `application`, at exactly the place the
/// `directories` crate put it (which Cascade used before), so existing data stays where it is:
/// `%APPDATA%\<organization>\<application>\data` on Windows, `~/Library/Application Support/dev.<organization>.<application>`
/// on macOS and iOS, and `$XDG_DATA_HOME/<application, lower case>` (else `~/.local/share/...`) elsewhere.
fn data_dir(organization: &str, application: &str) -> Option<PathBuf> {
    if cfg!(windows) {
        let roaming = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| home_dir().map(|h| h.join("AppData").join("Roaming")))?;
        return Some(roaming.join(organization).join(application).join("data"));
    }
    if cfg!(any(target_os = "macos", target_os = "ios")) {
        return Some(
            home_dir()?.join("Library").join("Application Support").join(format!("dev.{organization}.{application}")),
        );
    }
    let name: String = application.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home_dir().map(|h| h.join(".local").join("share")))?;
    Some(base.join(name))
}

/// The folder Cascade keeps its own data in: `CASCADE_HOME` when set, else the platform's data folder.
pub fn root() -> PathBuf {
    if let Some(home) = std::env::var_os("CASCADE_HOME").filter(|h| !h.is_empty()) {
        return PathBuf::from(home);
    }
    data_dir("Cascade", "Cascade").unwrap_or_else(|| PathBuf::from(".cascade-global"))
}

/// The workspace folder as an absolute path, created if missing. Windows
/// paths lose the `\\?\` prefix that canonicalizing adds when the plain form is a drive path.
pub fn canonical_workspace(path: &Path) -> Result<PathBuf> {
    fs::create_dir_all(path)?;
    let canonical = fs::canonicalize(path)?;
    let text = canonical.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
            return Ok(PathBuf::from(rest));
        }
    }
    Ok(canonical)
}

/// Writes `data` to a temporary file next to `path`, flushes it to disk and renames it over `path`, so a reader sees
/// the old file or the new one and never a half-written one.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let parent = path.parent().context("path has no parent directory")?;
    fs::create_dir_all(parent)?;
    let name = path.file_name().context("path has no file name")?.to_string_lossy();
    let tmp = parent.join(format!(
        ".{name}.{}.{}.tmp",
        if cfg!(target_arch = "wasm32") { 0 } else { std::process::id() },
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

pub fn previous_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".prev");
    path.with_file_name(name)
}

pub fn write_kept(path: &Path, data: &[u8]) -> Result<()> {
    if path.is_file() && fs::metadata(path).is_ok_and(|m| m.len() > 0) {
        let _ = fs::copy(path, previous_path(path));
    }
    write_atomic(path, data)
}

pub fn read_kept<T>(path: &Path, read: impl Fn(&Path) -> Result<T>) -> Result<T> {
    match read(path) {
        Ok(value) => Ok(value),
        Err(error) => {
            let previous = previous_path(path);
            if !previous.is_file() {
                return Err(error);
            }
            let value = read(&previous).map_err(|_| error)?;
            let _ = fs::copy(&previous, path);
            ROLLBACKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(value)
        }
    }
}

pub static ROLLBACKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
