//! The event model: what changed (`EventKind` with its sub-kinds) and where (`paths`).

use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AccessMode {
    Any,
    Execute,
    Read,
    Write,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AccessKind {
    Any,
    Read,
    Open(AccessMode),
    Close(AccessMode),
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum CreateKind {
    Any,
    File,
    Folder,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DataChange {
    Any,
    Size,
    Content,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MetadataKind {
    Any,
    AccessTime,
    WriteTime,
    Permissions,
    Ownership,
    Extended,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RenameMode {
    Any,
    To,
    From,
    Both,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ModifyKind {
    Any,
    Data(DataChange),
    Metadata(MetadataKind),
    Name(RenameMode),
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RemoveKind {
    Any,
    File,
    Folder,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub enum EventKind {
    #[default]
    Any,
    Access(AccessKind),
    Create(CreateKind),
    Modify(ModifyKind),
    Remove(RemoveKind),
    Other,
}

impl EventKind {
    pub fn is_access(&self) -> bool {
        matches!(self, EventKind::Access(_))
    }

    pub fn is_create(&self) -> bool {
        matches!(self, EventKind::Create(_))
    }

    pub fn is_modify(&self) -> bool {
        matches!(self, EventKind::Modify(_))
    }

    pub fn is_remove(&self) -> bool {
        matches!(self, EventKind::Remove(_))
    }

    pub fn is_other(&self) -> bool {
        matches!(self, EventKind::Other)
    }
}

/// Extra details; only the rename cookie is filled, on Linux.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct EventAttributes {
    tracker: Option<usize>,
}

impl EventAttributes {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn tracker(&self) -> Option<usize> {
        self.tracker
    }

    pub fn set_tracker(&mut self, tracker: usize) {
        self.tracker = Some(tracker);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Event {
    pub kind: EventKind,
    pub paths: Vec<PathBuf>,
    pub attrs: EventAttributes,
}

impl Event {
    pub fn new(kind: EventKind) -> Event {
        Event { kind, paths: Vec::new(), attrs: EventAttributes::default() }
    }

    pub fn add_path(mut self, path: PathBuf) -> Event {
        self.paths.push(path);
        self
    }

    pub fn set_tracker(mut self, tracker: usize) -> Event {
        self.attrs.set_tracker(tracker);
        self
    }

    pub fn tracker(&self) -> Option<usize> {
        self.attrs.tracker()
    }
}
