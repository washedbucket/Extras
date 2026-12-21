//! File system access. Every call runs the std function on the blocking pool, as tokio does; `File` reads and
//! writes through a background buffer.

use crate::io::{AsyncRead, AsyncSeek, AsyncWrite, Blocking, ReadBuf};
use std::fs::{Metadata, Permissions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

async fn run<T: Send + 'static>(f: impl FnOnce() -> io::Result<T> + Send + 'static) -> io::Result<T> {
    match crate::task::spawn_blocking(f).await {
        Ok(r) => r,
        Err(e) => Err(io::Error::other(e.to_string())),
    }
}

fn own(p: impl AsRef<Path>) -> PathBuf {
    p.as_ref().to_path_buf()
}

pub async fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let p = own(path);
    run(move || std::fs::read(p)).await
}

pub async fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    let p = own(path);
    run(move || std::fs::read_to_string(p)).await
}

pub async fn write(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> io::Result<()> {
    let (p, c) = (own(path), contents.as_ref().to_vec());
    run(move || std::fs::write(p, c)).await
}

pub async fn create_dir(path: impl AsRef<Path>) -> io::Result<()> {
    let p = own(path);
    run(move || std::fs::create_dir(p)).await
}

pub async fn create_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    let p = own(path);
    run(move || std::fs::create_dir_all(p)).await
}

pub async fn remove_file(path: impl AsRef<Path>) -> io::Result<()> {
    let p = own(path);
    run(move || std::fs::remove_file(p)).await
}

pub async fn remove_dir(path: impl AsRef<Path>) -> io::Result<()> {
    let p = own(path);
    run(move || std::fs::remove_dir(p)).await
}

pub async fn remove_dir_all(path: impl AsRef<Path>) -> io::Result<()> {
    let p = own(path);
    run(move || std::fs::remove_dir_all(p)).await
}

pub async fn rename(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    let (a, b) = (own(from), own(to));
    run(move || std::fs::rename(a, b)).await
}

pub async fn copy(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<u64> {
    let (a, b) = (own(from), own(to));
    run(move || std::fs::copy(a, b)).await
}

pub async fn hard_link(original: impl AsRef<Path>, link: impl AsRef<Path>) -> io::Result<()> {
    let (a, b) = (own(original), own(link));
    run(move || std::fs::hard_link(a, b)).await
}

pub async fn metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    let p = own(path);
    run(move || std::fs::metadata(p)).await
}

pub async fn symlink_metadata(path: impl AsRef<Path>) -> io::Result<Metadata> {
    let p = own(path);
    run(move || std::fs::symlink_metadata(p)).await
}

pub async fn canonicalize(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let p = own(path);
    run(move || std::fs::canonicalize(p)).await
}

pub async fn read_link(path: impl AsRef<Path>) -> io::Result<PathBuf> {
    let p = own(path);
    run(move || std::fs::read_link(p)).await
}

pub async fn set_permissions(path: impl AsRef<Path>, perm: Permissions) -> io::Result<()> {
    let p = own(path);
    run(move || std::fs::set_permissions(p, perm)).await
}

pub async fn try_exists(path: impl AsRef<Path>) -> io::Result<bool> {
    let p = own(path);
    run(move || p.try_exists()).await
}

#[cfg(unix)]
pub async fn symlink(original: impl AsRef<Path>, link: impl AsRef<Path>) -> io::Result<()> {
    let (a, b) = (own(original), own(link));
    run(move || std::os::unix::fs::symlink(a, b)).await
}

pub async fn read_dir(path: impl AsRef<Path>) -> io::Result<ReadDir> {
    let p = own(path);
    let inner = run(move || std::fs::read_dir(p)).await?;
    Ok(ReadDir { inner: Some(inner) })
}

/// A directory listing, read one entry at a time on the blocking pool.
#[derive(Debug)]
pub struct ReadDir {
    inner: Option<std::fs::ReadDir>,
}

impl ReadDir {
    pub async fn next_entry(&mut self) -> io::Result<Option<DirEntry>> {
        let Some(mut inner) = self.inner.take() else { return Ok(None) };
        let (inner, next) = crate::task::spawn_blocking(move || {
            let next = inner.next();
            (inner, next)
        })
        .await
        .map_err(io::Error::from)?;
        match next {
            None => Ok(None),
            Some(entry) => {
                self.inner = Some(inner);
                Ok(Some(DirEntry { inner: Arc::new(entry?) }))
            }
        }
    }
}

#[derive(Debug)]
pub struct DirEntry {
    inner: Arc<std::fs::DirEntry>,
}

impl DirEntry {
    pub fn path(&self) -> PathBuf {
        self.inner.path()
    }

    pub fn file_name(&self) -> std::ffi::OsString {
        self.inner.file_name()
    }

    pub async fn metadata(&self) -> io::Result<Metadata> {
        let e = self.inner.clone();
        run(move || e.metadata()).await
    }

    pub async fn file_type(&self) -> io::Result<std::fs::FileType> {
        let e = self.inner.clone();
        run(move || e.file_type()).await
    }
}

/// Lets the shared std file be read, written and moved through `&File`.
#[derive(Debug)]
pub(crate) struct Shared(Arc<std::fs::File>);

impl Read for Shared {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (&*self.0).read(buf)
    }
}

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        (&*self.0).write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        (&*self.0).flush()
    }
}

impl Seek for Shared {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        (&*self.0).seek(pos)
    }
}

/// An open file.
#[derive(Debug)]
pub struct File {
    std: Arc<std::fs::File>,
    inner: Blocking<Shared>,
}

impl File {
    pub async fn open(path: impl AsRef<Path>) -> io::Result<File> {
        let p = own(path);
        Ok(File::from_std(run(move || std::fs::File::open(p)).await?))
    }

    pub async fn create(path: impl AsRef<Path>) -> io::Result<File> {
        let p = own(path);
        Ok(File::from_std(run(move || std::fs::File::create(p)).await?))
    }

    pub async fn create_new(path: impl AsRef<Path>) -> io::Result<File> {
        let p = own(path);
        Ok(File::from_std(run(move || std::fs::File::create_new(p)).await?))
    }

    pub fn options() -> OpenOptions {
        OpenOptions::new()
    }

    pub fn from_std(file: std::fs::File) -> File {
        let std = Arc::new(file);
        File { inner: Blocking::seekable(Shared(std.clone())), std }
    }

    /// Waits for buffered writes to land, then runs `f` on the std file.
    async fn after_writes<T: Send + 'static>(
        &mut self,
        f: impl FnOnce(&std::fs::File) -> io::Result<T> + Send + 'static,
    ) -> io::Result<T> {
        std::future::poll_fn(|cx| Pin::new(&mut self.inner).poll_flush(cx)).await?;
        let std = self.std.clone();
        run(move || f(&std)).await
    }

    pub async fn metadata(&self) -> io::Result<Metadata> {
        let std = self.std.clone();
        run(move || std.metadata()).await
    }

    pub async fn sync_all(&mut self) -> io::Result<()> {
        self.after_writes(|f| f.sync_all()).await
    }

    pub async fn sync_data(&mut self) -> io::Result<()> {
        self.after_writes(|f| f.sync_data()).await
    }

    pub async fn set_len(&mut self, size: u64) -> io::Result<()> {
        self.after_writes(move |f| f.set_len(size)).await
    }

    pub async fn set_permissions(&self, perm: Permissions) -> io::Result<()> {
        let std = self.std.clone();
        run(move || std.set_permissions(perm)).await
    }

    pub async fn try_clone(&self) -> io::Result<File> {
        let std = self.std.clone();
        Ok(File::from_std(run(move || std.try_clone()).await?))
    }

    pub async fn into_std(mut self) -> std::fs::File {
        let _ = std::future::poll_fn(|cx| Pin::new(&mut self.inner).poll_flush(cx)).await;
        let File { std, inner } = self;
        drop(inner.into_inner().await);
        Arc::try_unwrap(std)
            .unwrap_or_else(|shared| shared.try_clone().expect("the file handle could not be duplicated"))
    }

    pub fn try_into_std(mut self) -> Result<std::fs::File, File> {
        if self.inner.try_inner_mut().is_none() {
            return Err(self);
        }
        let File { std, inner } = self;
        drop(inner);
        Arc::try_unwrap(std).map_err(File::from_std_arc)
    }

    fn from_std_arc(std: Arc<std::fs::File>) -> File {
        File { inner: Blocking::seekable(Shared(std.clone())), std }
    }
}

impl From<std::fs::File> for File {
    fn from(f: std::fs::File) -> Self {
        File::from_std(f)
    }
}

impl AsyncRead for File {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for File {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

impl AsyncSeek for File {
    fn start_seek(mut self: Pin<&mut Self>, position: SeekFrom) -> io::Result<()> {
        Pin::new(&mut self.inner).start_seek(position)
    }
    fn poll_complete(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<u64>> {
        Pin::new(&mut self.inner).poll_complete(cx)
    }
}

#[cfg(unix)]
impl std::os::fd::AsRawFd for File {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        self.std.as_raw_fd()
    }
}

#[cfg(windows)]
impl std::os::windows::io::AsRawHandle for File {
    fn as_raw_handle(&self) -> std::os::windows::io::RawHandle {
        self.std.as_raw_handle()
    }
}

/// Options for opening a file; the same builder as std, with an async `open`.
#[derive(Debug, Clone)]
pub struct OpenOptions(std::fs::OpenOptions);

impl OpenOptions {
    pub fn new() -> Self {
        OpenOptions(std::fs::OpenOptions::new())
    }

    pub fn read(&mut self, on: bool) -> &mut Self {
        self.0.read(on);
        self
    }

    pub fn write(&mut self, on: bool) -> &mut Self {
        self.0.write(on);
        self
    }

    pub fn append(&mut self, on: bool) -> &mut Self {
        self.0.append(on);
        self
    }

    pub fn truncate(&mut self, on: bool) -> &mut Self {
        self.0.truncate(on);
        self
    }

    pub fn create(&mut self, on: bool) -> &mut Self {
        self.0.create(on);
        self
    }

    pub fn create_new(&mut self, on: bool) -> &mut Self {
        self.0.create_new(on);
        self
    }

    #[cfg(unix)]
    pub fn mode(&mut self, mode: u32) -> &mut Self {
        std::os::unix::fs::OpenOptionsExt::mode(&mut self.0, mode);
        self
    }

    pub async fn open(&self, path: impl AsRef<Path>) -> io::Result<File> {
        let (options, p) = (self.0.clone(), own(path));
        Ok(File::from_std(run(move || options.open(p)).await?))
    }
}

impl Default for OpenOptions {
    fn default() -> Self {
        OpenOptions::new()
    }
}

impl From<std::fs::OpenOptions> for OpenOptions {
    fn from(o: std::fs::OpenOptions) -> Self {
        OpenOptions(o)
    }
}
