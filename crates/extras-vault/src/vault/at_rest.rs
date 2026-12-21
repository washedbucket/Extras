//! Encryption at rest for user content written as files: notes, Studio projects and documents. Chats,
//! pictures, artifacts, 3D models, memory and notebooks are already vault records; this puts the
//! remaining content files into the same scheme. Nothing asks the user for a password, and the files
//! are still unreadable on disk:
//!
//! - Every file gets a fresh random 256-bit key on every save (XChaCha20-Poly1305).
//! - That key is wrapped by the workspace's current *data key*.
//! - The data key is a new random generation each time Cascade starts and exits (`rotate`). Only the
//!   header of each file is rewrapped, so a data key held in memory during one run opens nothing
//!   written after that run.
//! - Data keys are derived from the root key and the generation stored in each file's header. The
//!   root key is protected by the operating system (Windows data protection, an owner-only file
//!   elsewhere), and a recovery file restores everything.
//!
//! Plain files still read as they are, so existing content keeps opening. `encrypt_tree` converts a
//! folder in place.

use super::{Rotation, is_sealed, master_key, open, read_bounded, rotate as rotate_vault, seal};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const PURPOSE: &str = "content";
const ID: &str = "file";
const MAX_FILE: u64 = 4 << 30;

struct State {
    workspace: PathBuf,
    roots: Vec<PathBuf>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_path_buf())
}

/// Unlocks content encryption for a workspace. Files written under `<workspace>/.cascade` and under any
/// folder added with `protect` are encrypted from then on.
pub fn init(workspace: &Path) -> Result<()> {
    master_key(workspace)?;
    let roots = vec![canonical(&workspace.join(".cascade"))];
    *STATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(State { workspace: workspace.to_path_buf(), roots });
    Ok(())
}

/// Adds a folder whose files are written encrypted (a notes vault, a Studio project folder).
pub fn protect(root: &Path) {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(state) = guard.as_mut() {
        let root = canonical(root);
        if !state.roots.contains(&root) {
            state.roots.push(root);
        }
    }
}

pub fn unlocked() -> bool {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

fn workspace() -> Option<PathBuf> {
    STATE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|s| s.workspace.clone())
}

/// Whether files written at `path` are encrypted.
pub fn is_protected(path: &Path) -> bool {
    let guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(state) = guard.as_ref() else { return false };
    let full = path
        .parent()
        .map(canonical)
        .map(|p| p.join(path.file_name().unwrap_or_default()))
        .unwrap_or_else(|| path.to_path_buf());
    state.roots.iter().any(|root| full.starts_with(root))
}

/// Decrypts `bytes` if they are an encrypted file, returns them unchanged otherwise.
pub fn decrypt(bytes: Vec<u8>) -> Result<Vec<u8>> {
    if !is_sealed(&bytes) {
        return Ok(bytes);
    }
    let workspace = workspace().context("encrypted content is locked: the workspace vault was not opened")?;
    let key = master_key(&workspace)?;
    Ok(open(&key, PURPOSE, ID, &bytes)?.to_vec())
}

/// Reads a content file, decrypting it when it is encrypted.
pub fn read(path: &Path) -> Result<Vec<u8>> {
    decrypt(read_bounded(path, MAX_FILE)?).with_context(|| format!("cannot open {}", path.display()))
}

/// Writes a content file atomically: encrypted under a protected folder, plain elsewhere.
pub fn write(path: &Path, plaintext: &[u8]) -> Result<()> {
    if is_protected(path) {
        let workspace = workspace().context("content encryption is locked")?;
        let key = master_key(&workspace)?;
        let sealed = seal(&key, PURPOSE, ID, plaintext)?;
        return crate::fs::write_atomic(path, &sealed);
    }
    crate::fs::write_atomic(path, plaintext)
}

/// Replaces the data key and rewraps every record of the workspace and the protected folders.
pub fn rotate() -> Result<Rotation> {
    let (workspace, roots) = {
        let guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let state = guard.as_ref().context("content encryption is not unlocked")?;
        (state.workspace.clone(), state.roots.clone())
    };
    rotate_vault(&workspace, &roots)
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Converted {
    pub encrypted: usize,
    pub failed: Vec<String>,
}

/// Encrypts every plain file under a folder in place and protects the folder from then on.
pub fn encrypt_tree(root: &Path) -> Result<Converted> {
    ensure!(unlocked(), "content encryption is not unlocked");
    protect(root);
    let mut files = Vec::new();
    super::walk(root, &mut files);
    let mut report = Converted::default();
    for path in files {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.ends_with(".tmp") || name == "master.key" {
            continue;
        }
        let result = (|| -> Result<bool> {
            let bytes = read_bounded(&path, MAX_FILE)?;
            if is_sealed(&bytes) {
                return Ok(false);
            }
            write(&path, &bytes)?;
            Ok(true)
        })();
        match result {
            Ok(true) => report.encrypted += 1,
            Ok(false) => {}
            Err(error) => report.failed.push(format!("{}: {error:#}", path.display())),
        }
    }
    Ok(report)
}

#[derive(Debug, Clone, Serialize)]
pub struct AtRestStatus {
    pub unlocked: bool,
    pub roots: Vec<String>,
}

pub fn status() -> AtRestStatus {
    let guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    match guard.as_ref() {
        Some(state) => {
            AtRestStatus { unlocked: true, roots: state.roots.iter().map(|r| r.display().to_string()).collect() }
        }
        None => AtRestStatus { unlocked: false, roots: vec![] },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypts_rotates_and_reads_back() {
        let dir = crate::tmp::tempdir().unwrap();
        let workspace = dir.path();
        // A record from before rotation existed (sealed under the root key, the old format).
        let old_record =
            super::super::seal(&super::super::master_key(workspace).unwrap(), "chat", "s1", b"old chat").unwrap();
        crate::fs::write_atomic(&workspace.join(".cascade").join("chat.bin"), &old_record).unwrap();
        init(workspace).unwrap();
        let notes = workspace.join("notes");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(notes.join("old.md"), b"plain before protection").unwrap();
        assert_eq!(encrypt_tree(&notes).unwrap().encrypted, 1);
        let file = notes.join("a.md");
        write(&file, b"secret note").unwrap();
        let raw = std::fs::read(&file).unwrap();
        assert!(is_sealed(&raw));
        assert!(!raw.windows(6).any(|w| w == b"secret"));
        let first = rotate().unwrap();
        assert!(first.rewrapped >= 3, "{first:?}");
        assert!(first.failed.is_empty());
        let second = rotate().unwrap();
        assert_ne!(first.key_id, second.key_id);
        assert_ne!(std::fs::read(&file).unwrap()[8..24], raw[8..24]);
        assert_eq!(read(&file).unwrap(), b"secret note");
        assert_eq!(read(&notes.join("old.md")).unwrap(), b"plain before protection");
        let chat = std::fs::read(workspace.join(".cascade").join("chat.bin")).unwrap();
        assert_eq!(
            &*super::super::open(&super::super::master_key(workspace).unwrap(), "chat", "s1", &chat).unwrap(),
            b"old chat"
        );
        // Outside a protected folder files stay plain.
        let outside = crate::tmp::tempdir().unwrap();
        write(&outside.path().join("x.md"), b"open").unwrap();
        assert_eq!(std::fs::read(outside.path().join("x.md")).unwrap(), b"open");
    }
}
