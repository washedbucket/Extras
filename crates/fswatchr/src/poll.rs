//! Watching by comparing snapshots, for systems with no native backend here (the BSDs).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use crate::event::{CreateKind, DataChange, ModifyKind, RemoveKind};
use crate::{Config, Error, Event, EventHandler, EventKind, RecursiveMode, Result, Watcher, WatcherKind, absolute};

/// How often the tree is read again. The configured interval is used only when it is shorter.
#[allow(dead_code)]
const INTERVAL: Duration = Duration::from_secs(1);

type Snapshot = HashMap<PathBuf, (bool, u64, Option<SystemTime>)>;
#[allow(dead_code)]
type Watches = Arc<Mutex<HashMap<PathBuf, (bool, Snapshot)>>>;

fn scan(path: &Path, recursive: bool, depth: usize, out: &mut Snapshot) {
    // Links are recorded, not followed, so a link loop cannot recurse for ever.
    let Ok(meta) = std::fs::symlink_metadata(path) else { return };
    out.insert(path.to_path_buf(), (meta.is_dir(), meta.len(), meta.modified().ok()));
    if meta.is_dir() && (depth == 0 || recursive) {
        for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
            scan(&entry.path(), recursive, depth + 1, out);
        }
    }
}

fn snapshot(path: &Path, recursive: bool) -> Snapshot {
    let mut out = Snapshot::new();
    scan(path, recursive, 0, &mut out);
    out
}

fn changes(old: &Snapshot, new: &Snapshot) -> Vec<(EventKind, PathBuf)> {
    let kind = |dir: bool| if dir { CreateKind::Folder } else { CreateKind::File };
    let gone = |dir: bool| if dir { RemoveKind::Folder } else { RemoveKind::File };
    let mut found = Vec::new();
    for (path, now) in new {
        match old.get(path) {
            None => found.push((EventKind::Create(kind(now.0)), path.clone())),
            Some(before) if !now.0 && before != now => {
                found.push((EventKind::Modify(ModifyKind::Data(DataChange::Any)), path.clone()))
            }
            _ => {}
        }
    }
    for (path, before) in old {
        if !new.contains_key(path) {
            found.push((EventKind::Remove(gone(before.0)), path.clone()));
        }
    }
    found
}

#[allow(dead_code)]
pub struct PollWatcher {
    watches: Watches,
}

impl Watcher for PollWatcher {
    fn new<F: EventHandler>(mut event_handler: F, config: Config) -> Result<Self> {
        let watches = Watches::default();
        let weak = Arc::downgrade(&watches);
        let interval = config.poll_interval().unwrap_or(INTERVAL).min(INTERVAL);
        std::thread::Builder::new().name("fswatchr-poll".into()).spawn(move || {
            // The thread ends when the watcher is dropped.
            while let Some(watches) = weak.upgrade() {
                let mut found = Vec::new();
                for (root, (recursive, seen)) in watches.lock().unwrap_or_else(|e| e.into_inner()).iter_mut() {
                    let now = snapshot(root, *recursive);
                    found.extend(changes(seen, &now));
                    *seen = now;
                }
                drop(watches);
                for (kind, path) in found {
                    event_handler.handle_event(Ok(Event::new(kind).add_path(path)));
                }
                std::thread::sleep(interval);
            }
        })?;
        Ok(PollWatcher { watches })
    }

    fn watch(&mut self, path: &Path, recursive_mode: RecursiveMode) -> Result<()> {
        let path = absolute(path)?;
        let recursive = recursive_mode.is_recursive();
        let seen = snapshot(&path, recursive);
        self.watches.lock().unwrap_or_else(|e| e.into_inner()).insert(path, (recursive, seen));
        Ok(())
    }

    fn unwatch(&mut self, path: &Path) -> Result<()> {
        let path = absolute(path).unwrap_or_else(|_| path.to_path_buf());
        self.watches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&path)
            .map(|_| ())
            .ok_or_else(Error::watch_not_found)
    }

    fn kind() -> WatcherKind {
        WatcherKind::PollWatcher
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_changed_and_removed_file_are_reported() {
        let dir = std::env::temp_dir().join(format!("fswatchr-poll-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a");
        let empty = snapshot(&dir, true);
        std::fs::write(&file, "1").unwrap();
        let made = snapshot(&dir, true);
        std::fs::write(&file, "22").unwrap();
        let grown = snapshot(&dir, true);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(changes(&empty, &made).iter().any(|(k, p)| k.is_create() && *p == file));
        assert!(changes(&made, &grown).iter().any(|(k, p)| k.is_modify() && *p == file));
        assert!(changes(&grown, &Snapshot::new()).iter().any(|(k, p)| k.is_remove() && *p == file));
    }
}
