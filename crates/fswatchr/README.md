# notify (Cascade's own)

A drop-in for the part of `notify` 8 the workspace uses, with no outside crates. Linux uses inotify, macOS FSEvents
(on a dispatch queue) and Windows ReadDirectoryChangesW, through my own FFI.

## Mirrored API

- `recommended_watcher`, `RecommendedWatcher`, `INotifyWatcher` / `FsEventWatcher` / `ReadDirectoryChangesWatcher`.
- `Watcher` (`new`, `watch`, `unwatch`, `configure`, `kind`), `RecursiveMode`, `Config`, `WatcherKind`.
- `EventHandler` for closures and `std::sync::mpsc::Sender<Result<Event>>`.
- `Event` (`kind`, `paths`, `attrs`), `EventKind` with `AccessKind`, `CreateKind`, `ModifyKind` (`DataChange`,
  `MetadataKind`, `RenameMode`), `RemoveKind`.
- `Error`, `ErrorKind`, `Result`.

## Known gaps

- No `PollWatcher`, `NullWatcher`, kqueue backend or debouncer.
- Windows starts one thread per watched path; FSEvents rebuilds its stream when the watch list changes.
- Rename pairs are linked only on Linux (the inotify cookie as the tracker).
