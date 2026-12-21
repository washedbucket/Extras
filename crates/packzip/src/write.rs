//! Writing archives: entries are buffered, compressed when the next one starts (or at `finish`), and written with
//! their sizes and CRC in the local header, so the output needs no seeking back. Zip64 fields appear only when a
//! size or offset needs them.

use crate::result::{ZipError, ZipResult};
use crate::{CompressionMethod, DateTime};
use std::io::{self, Seek, Write};

/// Per-entry settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileOptions<'k, T: FileOptionExtension = ()> {
    compression_method: CompressionMethod,
    compression_level: Option<i64>,
    last_modified_time: DateTime,
    permissions: Option<u32>,
    large_file: bool,
    _marker: std::marker::PhantomData<&'k T>,
}

/// Extra per-entry data some options carry; nothing here uses it.
pub trait FileOptionExtension: Default + Clone + Copy + PartialEq + Eq + std::fmt::Debug {}
impl FileOptionExtension for () {}

pub type SimpleFileOptions = FileOptions<'static, ()>;

impl<T: FileOptionExtension> Default for FileOptions<'_, T> {
    fn default() -> Self {
        FileOptions {
            compression_method: CompressionMethod::Deflated,
            compression_level: None,
            last_modified_time: DateTime::now_utc(),
            permissions: None,
            large_file: false,
            _marker: std::marker::PhantomData,
        }
    }
}

impl<'k, T: FileOptionExtension> FileOptions<'k, T> {
    pub fn compression_method(mut self, method: CompressionMethod) -> Self {
        self.compression_method = method;
        self
    }

    pub fn compression_level(mut self, level: Option<i64>) -> Self {
        self.compression_level = level;
        self
    }

    pub fn last_modified_time(mut self, time: DateTime) -> Self {
        self.last_modified_time = time;
        self
    }

    pub fn unix_permissions(mut self, mode: u32) -> Self {
        self.permissions = Some(mode & 0o777);
        self
    }

    pub fn large_file(mut self, large: bool) -> Self {
        self.large_file = large;
        self
    }
}

struct Written {
    name: Vec<u8>,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    offset: u64,
    time: u16,
    date: u16,
    external: u32,
    unix: bool,
}

struct Pending {
    name: String,
    options: SimpleFileOptions,
    data: Vec<u8>,
    dir: bool,
}

/// Writes a ZIP archive.
pub struct ZipWriter<W: Write + Seek> {
    inner: Option<W>,
    written: Vec<Written>,
    pending: Option<Pending>,
    offset: u64,
    comment: Vec<u8>,
}

impl<W: Write + Seek> ZipWriter<W> {
    pub fn new(mut inner: W) -> ZipWriter<W> {
        let offset = inner.stream_position().unwrap_or(0);
        ZipWriter { inner: Some(inner), written: Vec::new(), pending: None, offset, comment: Vec::new() }
    }

    pub fn set_comment<S: Into<String>>(&mut self, comment: S) {
        self.comment = comment.into().into_bytes();
    }

    fn out(&mut self) -> ZipResult<&mut W> {
        self.inner.as_mut().ok_or(ZipError::UnsupportedArchive("the writer is already finished"))
    }

    pub fn start_file<S: Into<String>, T: FileOptionExtension>(
        &mut self,
        name: S,
        options: FileOptions<'_, T>,
    ) -> ZipResult<()> {
        self.flush_pending()?;
        let options = SimpleFileOptions {
            compression_method: options.compression_method,
            compression_level: options.compression_level,
            last_modified_time: options.last_modified_time,
            permissions: options.permissions,
            large_file: options.large_file,
            _marker: std::marker::PhantomData,
        };
        self.pending = Some(Pending { name: name.into().replace('\\', "/"), options, data: Vec::new(), dir: false });
        Ok(())
    }

    pub fn add_directory<S: Into<String>, T: FileOptionExtension>(
        &mut self,
        name: S,
        options: FileOptions<'_, T>,
    ) -> ZipResult<()> {
        let mut name = name.into().replace('\\', "/");
        if !name.ends_with('/') {
            name.push('/');
        }
        self.start_file(name, options.compression_method(CompressionMethod::Stored))?;
        if let Some(p) = &mut self.pending {
            p.dir = true;
        }
        self.flush_pending()
    }

    fn flush_pending(&mut self) -> ZipResult<()> {
        let Some(p) = self.pending.take() else { return Ok(()) };
        let crc = crate::crc32(&p.data);
        let (method, body) = match p.options.compression_method {
            CompressionMethod::Stored => (0u16, p.data.clone()),
            CompressionMethod::Deflated => {
                let level = p.options.compression_level.unwrap_or(6).clamp(0, 9) as u32;
                let packed = crate::deflate::deflate(&p.data, level);
                // Data that does not shrink is stored, as zip tools do.
                if packed.len() >= p.data.len() && !p.data.is_empty() { (0u16, p.data.clone()) } else { (8u16, packed) }
            }
            CompressionMethod::Unsupported(_) => {
                return Err(ZipError::UnsupportedArchive("compression method not supported"));
            }
        };
        let name = p.name.into_bytes();
        let size = p.data.len() as u64;
        let compressed = body.len() as u64;
        let offset = self.offset;
        let zip64 = p.options.large_file || size >= 0xFFFF_FFFF || compressed >= 0xFFFF_FFFF;
        let (time, date) = (p.options.last_modified_time.timepart(), p.options.last_modified_time.datepart());
        let mut header = Vec::with_capacity(30 + name.len() + 20);
        header.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        header.extend_from_slice(&(if zip64 { 45u16 } else { 20u16 }).to_le_bytes());
        // UTF-8 names
        header.extend_from_slice(&0x0800u16.to_le_bytes());
        header.extend_from_slice(&method.to_le_bytes());
        header.extend_from_slice(&time.to_le_bytes());
        header.extend_from_slice(&date.to_le_bytes());
        header.extend_from_slice(&crc.to_le_bytes());
        let (c32, s32) = if zip64 { (0xFFFF_FFFFu32, 0xFFFF_FFFFu32) } else { (compressed as u32, size as u32) };
        header.extend_from_slice(&c32.to_le_bytes());
        header.extend_from_slice(&s32.to_le_bytes());
        header.extend_from_slice(&(name.len() as u16).to_le_bytes());
        header.extend_from_slice(&(if zip64 { 20u16 } else { 0 }).to_le_bytes());
        header.extend_from_slice(&name);
        if zip64 {
            header.extend_from_slice(&1u16.to_le_bytes());
            header.extend_from_slice(&16u16.to_le_bytes());
            header.extend_from_slice(&size.to_le_bytes());
            header.extend_from_slice(&compressed.to_le_bytes());
        }
        let out = self.out()?;
        out.write_all(&header)?;
        out.write_all(&body)?;
        self.offset += header.len() as u64 + compressed;
        let mode = p.options.permissions.map(|m| m | if p.dir { 0o040000 } else { 0o100000 });
        let external = mode.map_or(if p.dir { 0x10 } else { 0 }, |m| (m << 16) | if p.dir { 0x10 } else { 0 });
        self.written.push(Written {
            name,
            method,
            crc,
            compressed,
            size,
            offset,
            time,
            date,
            external,
            unix: mode.is_some(),
        });
        Ok(())
    }

    /// Writes the central directory and returns the inner writer.
    pub fn finish(mut self) -> ZipResult<W> {
        self.flush_pending()?;
        let dir_start = self.offset;
        let mut dir = Vec::new();
        for w in &self.written {
            let mut extra = Vec::new();
            let big = |v: u64| v >= 0xFFFF_FFFF;
            for v in [w.size, w.compressed, w.offset] {
                if big(v) {
                    extra.extend_from_slice(&v.to_le_bytes());
                }
            }
            let zip64 = !extra.is_empty();
            dir.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            let made_by: u16 = if w.unix { (3 << 8) | 45 } else { 45 };
            dir.extend_from_slice(&made_by.to_le_bytes());
            dir.extend_from_slice(&(if zip64 { 45u16 } else { 20u16 }).to_le_bytes());
            dir.extend_from_slice(&0x0800u16.to_le_bytes());
            dir.extend_from_slice(&w.method.to_le_bytes());
            dir.extend_from_slice(&w.time.to_le_bytes());
            dir.extend_from_slice(&w.date.to_le_bytes());
            dir.extend_from_slice(&w.crc.to_le_bytes());
            let clamp = |v: u64| if big(v) { 0xFFFF_FFFFu32 } else { v as u32 };
            dir.extend_from_slice(&clamp(w.compressed).to_le_bytes());
            dir.extend_from_slice(&clamp(w.size).to_le_bytes());
            dir.extend_from_slice(&(w.name.len() as u16).to_le_bytes());
            dir.extend_from_slice(&(if zip64 { 4 + extra.len() as u16 } else { 0 }).to_le_bytes());
            // comment
            dir.extend_from_slice(&0u16.to_le_bytes());
            // disk
            dir.extend_from_slice(&0u16.to_le_bytes());
            // internal attributes
            dir.extend_from_slice(&0u16.to_le_bytes());
            dir.extend_from_slice(&w.external.to_le_bytes());
            dir.extend_from_slice(&clamp(w.offset).to_le_bytes());
            dir.extend_from_slice(&w.name);
            if zip64 {
                dir.extend_from_slice(&1u16.to_le_bytes());
                dir.extend_from_slice(&(extra.len() as u16).to_le_bytes());
                dir.extend_from_slice(&extra);
            }
        }
        let count = self.written.len() as u64;
        let dir_len = dir.len() as u64;
        let mut end = Vec::new();
        let zip64_end = count >= 0xFFFF || dir_start >= 0xFFFF_FFFF || dir_len >= 0xFFFF_FFFF;
        if zip64_end {
            let at = dir_start + dir_len;
            end.extend_from_slice(&0x0606_4b50u32.to_le_bytes());
            end.extend_from_slice(&44u64.to_le_bytes());
            end.extend_from_slice(&45u16.to_le_bytes());
            end.extend_from_slice(&45u16.to_le_bytes());
            end.extend_from_slice(&0u32.to_le_bytes());
            end.extend_from_slice(&0u32.to_le_bytes());
            end.extend_from_slice(&count.to_le_bytes());
            end.extend_from_slice(&count.to_le_bytes());
            end.extend_from_slice(&dir_len.to_le_bytes());
            end.extend_from_slice(&dir_start.to_le_bytes());
            end.extend_from_slice(&0x0706_4b50u32.to_le_bytes());
            end.extend_from_slice(&0u32.to_le_bytes());
            end.extend_from_slice(&at.to_le_bytes());
            end.extend_from_slice(&1u32.to_le_bytes());
        }
        let c16 = count.min(0xFFFF) as u16;
        end.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes());
        end.extend_from_slice(&c16.to_le_bytes());
        end.extend_from_slice(&c16.to_le_bytes());
        end.extend_from_slice(&(dir_len.min(0xFFFF_FFFF) as u32).to_le_bytes());
        end.extend_from_slice(&(dir_start.min(0xFFFF_FFFF) as u32).to_le_bytes());
        let comment = std::mem::take(&mut self.comment);
        end.extend_from_slice(&(comment.len().min(0xFFFF) as u16).to_le_bytes());
        end.extend_from_slice(&comment[..comment.len().min(0xFFFF)]);
        let mut out = self.inner.take().ok_or(ZipError::UnsupportedArchive("the writer is already finished"))?;
        out.write_all(&dir)?;
        out.write_all(&end)?;
        out.flush()?;
        Ok(out)
    }
}

impl<W: Write + Seek> Write for ZipWriter<W> {
    /// Adds bytes to the entry started last.
    ///
    /// Current limit: the entry is held in memory until the next entry or `finish`, so its sizes go in the local header
    /// with no seeking back; stream with a data descriptor if entries larger than memory must be written.
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match &mut self.pending {
            Some(p) => {
                p.data.extend_from_slice(buf);
                Ok(buf.len())
            }
            None => Err(io::Error::other("no file has been started")),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<W: Write + Seek> Drop for ZipWriter<W> {
    fn drop(&mut self) {
        // An unfinished writer still leaves a readable archive, as the real crate tries to.
        if self.inner.is_some() {
            let me = ZipWriter {
                inner: self.inner.take(),
                written: std::mem::take(&mut self.written),
                pending: self.pending.take(),
                offset: self.offset,
                comment: std::mem::take(&mut self.comment),
            };
            let _ = me.finish();
        }
    }
}
