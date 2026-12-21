//! A small, bounded ZIP reader: lists the entries from the central directory (zip64 included, as PyTorch checkpoints
//! and large exports use it) and reads stored or deflated entries up to a size limit, checking each entry's CRC-32 and
//! refusing archives that point outside the file. It reads from a file or from memory, so every part of Cascade that
//! opens archives (documents, imports, checkpoints, health exports) shares this one reader instead of a ZIP crate.

use anyhow::{Context, Result, bail, ensure};
use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;

const END_SIGNATURE: u32 = 0x0605_4b50;
const ZIP64_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
const ZIP64_END_SIGNATURE: u32 = 0x0606_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const ZIP64_EXTRA: u16 = 0x0001;
const MAX_ENTRIES: usize = 200_000;
const MAX_COMMENT: u64 = 65_535;
/// The central directory is read into memory; no real archive needs more than this for its listing.
const MAX_DIRECTORY: u64 = 256 << 20;

#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    pub compressed: u64,
    pub size: u64,
    crc: u32,
    offset: u64,
}

pub struct Archive<R: Read + Seek = File> {
    file: R,
    length: u64,
    pub entries: Vec<Entry>,
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight bytes"))
}

impl Archive<File> {
    pub fn open(path: &Path) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
        Self::from_reader(file).with_context(|| format!("{} is not a readable zip archive", path.display()))
    }
}

impl<'a> Archive<Cursor<&'a [u8]>> {
    /// An archive already in memory.
    pub fn from_bytes(bytes: &'a [u8]) -> Result<Self> {
        Self::from_reader(Cursor::new(bytes))
    }
}

impl<R: Read + Seek> Archive<R> {
    pub fn from_reader(mut file: R) -> Result<Self> {
        let length = file.seek(SeekFrom::End(0))?;
        ensure!(length >= 22, "the file is too small to be a zip archive");
        let tail_length = length.min(22 + MAX_COMMENT);
        let tail_start = length - tail_length;
        file.seek(SeekFrom::Start(tail_start))?;
        let mut tail = vec![0u8; tail_length as usize];
        file.read_exact(&mut tail)?;
        let end = (0..=tail.len() - 22)
            .rev()
            .find(|&i| u32_at(&tail, i) == END_SIGNATURE)
            .context("the file is not a zip archive")?;
        let mut count = u16_at(&tail, end + 10) as u64;
        let mut directory_size = u32_at(&tail, end + 12) as u64;
        let mut directory_offset = u32_at(&tail, end + 16) as u64;
        if count == 0xffff || directory_size == 0xffff_ffff || directory_offset == 0xffff_ffff {
            // Zip64: a locator just before the end record points at the zip64 end record with the real values.
            let locator = (tail_start + end as u64).checked_sub(20).context("the zip64 locator is missing")?;
            file.seek(SeekFrom::Start(locator))?;
            let mut found = [0u8; 20];
            file.read_exact(&mut found)?;
            ensure!(u32_at(&found, 0) == ZIP64_LOCATOR_SIGNATURE, "the zip64 locator is missing");
            let record = u64_at(&found, 8);
            ensure!(record.checked_add(56).is_some_and(|e| e <= length), "the zip64 end record lies outside the file");
            file.seek(SeekFrom::Start(record))?;
            let mut zip64 = [0u8; 56];
            file.read_exact(&mut zip64)?;
            ensure!(u32_at(&zip64, 0) == ZIP64_END_SIGNATURE, "the zip64 end record is corrupt");
            count = u64_at(&zip64, 32);
            directory_size = u64_at(&zip64, 40);
            directory_offset = u64_at(&zip64, 48);
        }
        ensure!(count <= MAX_ENTRIES as u64, "the archive lists more than {MAX_ENTRIES} entries");
        ensure!(directory_size <= MAX_DIRECTORY, "the zip central directory is too large");
        ensure!(
            directory_offset.checked_add(directory_size).is_some_and(|e| e <= length),
            "the zip central directory lies outside the file"
        );
        file.seek(SeekFrom::Start(directory_offset))?;
        let mut directory = vec![0u8; directory_size as usize];
        file.read_exact(&mut directory)?;
        let mut entries = Vec::with_capacity(count as usize);
        let mut at = 0usize;
        for _ in 0..count {
            ensure!(
                at + 46 <= directory.len() && u32_at(&directory, at) == CENTRAL_SIGNATURE,
                "the zip central directory is corrupt"
            );
            let flags = u16_at(&directory, at + 8);
            let method = u16_at(&directory, at + 10);
            let crc = u32_at(&directory, at + 16);
            let mut compressed = u32_at(&directory, at + 20) as u64;
            let mut size = u32_at(&directory, at + 24) as u64;
            let name_length = u16_at(&directory, at + 28) as usize;
            let extra_length = u16_at(&directory, at + 30) as usize;
            let comment_length = u16_at(&directory, at + 32) as usize;
            let mut offset = u32_at(&directory, at + 42) as u64;
            let next = at + 46 + name_length + extra_length + comment_length;
            ensure!(next <= directory.len(), "the zip central directory is corrupt");
            let name = String::from_utf8_lossy(&directory[at + 46..at + 46 + name_length]).replace('\\', "/");
            // Zip64 extra field: the 64-bit values of exactly those fields that read all ones, in this order.
            let extra = &directory[at + 46 + name_length..at + 46 + name_length + extra_length];
            let mut e = 0usize;
            while e + 4 <= extra.len() {
                let (id, len) = (u16_at(extra, e), u16_at(extra, e + 2) as usize);
                let body = extra.get(e + 4..e + 4 + len).context("a zip extra field is truncated")?;
                if id == ZIP64_EXTRA {
                    let mut f = 0usize;
                    for field in [&mut size, &mut compressed, &mut offset] {
                        if *field == 0xffff_ffff {
                            ensure!(f + 8 <= body.len(), "a zip64 extra field is truncated");
                            *field = u64_at(body, f);
                            f += 8;
                        }
                    }
                }
                e += 4 + len;
            }
            if flags & 1 == 0 && !name.ends_with('/') {
                entries.push(Entry { name, method, compressed, size, crc, offset });
            }
            at = next;
        }
        Ok(Self { file, length, entries })
    }

    /// The entry called `name`, if the archive has one.
    pub fn entry(&self, name: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.name == name)
    }

    /// Reads the entry called `name`, up to `limit` bytes.
    pub fn read_named(&mut self, name: &str, limit: u64) -> Result<Vec<u8>> {
        let entry = self.entry(name).with_context(|| format!("the archive has no {name}"))?.clone();
        self.read(&entry, limit)
    }

    /// Streams an entry instead of reading it whole (for exports of several gigabytes); the checksum is checked when
    /// the stream reaches its end, and a mismatch is a read error.
    pub fn stream(&mut self, entry: &Entry) -> Result<Box<dyn Read + '_>> {
        ensure!(
            entry.offset.checked_add(30).is_some_and(|e| e <= self.length),
            "the zip entry {} lies outside the file",
            entry.name
        );
        self.file.seek(SeekFrom::Start(entry.offset))?;
        let mut header = [0u8; 30];
        self.file.read_exact(&mut header)?;
        ensure!(u32_at(&header, 0) == LOCAL_SIGNATURE, "the zip entry {} is corrupt", entry.name);
        let start = entry.offset + 30 + u16_at(&header, 26) as u64 + u16_at(&header, 28) as u64;
        ensure!(
            start.checked_add(entry.compressed).is_some_and(|e| e <= self.length),
            "the zip entry {} lies outside the file",
            entry.name
        );
        self.file.seek(SeekFrom::Start(start))?;
        let raw = (&mut self.file).take(entry.compressed);
        let inner: Box<dyn Read + '_> = match entry.method {
            0 => Box::new(raw),
            8 => Box::new(crate::flate::read::DeflateDecoder::new(raw)),
            other => bail!("{} uses unsupported zip compression method {other}", entry.name),
        };
        Ok(Box::new(Checked {
            inner: inner.take(entry.size),
            crc: crate::flate::Crc::new(),
            expected: entry.crc,
            size: entry.size,
        }))
    }

    pub fn read(&mut self, entry: &Entry, limit: u64) -> Result<Vec<u8>> {
        ensure!(entry.size <= limit, "{} is larger than the {} MiB limit", entry.name, limit >> 20);
        ensure!(
            entry.compressed == 0 || entry.size / entry.compressed.max(1) <= 1024,
            "{} has an implausible compression ratio",
            entry.name
        );
        ensure!(
            entry.offset.checked_add(30).is_some_and(|e| e <= self.length),
            "the zip entry {} lies outside the file",
            entry.name
        );
        self.file.seek(SeekFrom::Start(entry.offset))?;
        let mut header = [0u8; 30];
        self.file.read_exact(&mut header)?;
        ensure!(u32_at(&header, 0) == LOCAL_SIGNATURE, "the zip entry {} is corrupt", entry.name);
        let skip = u16_at(&header, 26) as u64 + u16_at(&header, 28) as u64;
        let start = entry.offset + 30 + skip;
        ensure!(
            start.checked_add(entry.compressed).is_some_and(|e| e <= self.length),
            "the zip entry {} lies outside the file",
            entry.name
        );
        self.file.seek(SeekFrom::Start(start))?;
        let raw = (&mut self.file).take(entry.compressed);
        let mut out = Vec::with_capacity(entry.size.min(64 << 20) as usize);
        match entry.method {
            0 => {
                raw.take(limit + 1).read_to_end(&mut out)?;
            }
            8 => {
                crate::flate::read::DeflateDecoder::new(raw)
                    .take(limit + 1)
                    .read_to_end(&mut out)
                    .with_context(|| format!("{} could not be decompressed", entry.name))?;
            }
            other => bail!("{} uses unsupported zip compression method {other}", entry.name),
        }
        ensure!(out.len() as u64 == entry.size, "{} decompressed to an unexpected size", entry.name);
        let mut crc = crate::flate::Crc::new();
        crc.update(&out);
        ensure!(crc.sum() == entry.crc, "{} is damaged (its checksum does not match)", entry.name);
        Ok(out)
    }
}

/// A stream that checks the entry's size and CRC-32 when it ends.
struct Checked<R: Read> {
    inner: std::io::Take<R>,
    crc: crate::flate::Crc,
    expected: u32,
    size: u64,
}

impl<R: Read> Read for Checked<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.crc.update(&buf[..n]);
        if n == 0
            && !buf.is_empty()
            && (u64::from(self.crc.amount()) != self.size & 0xffff_ffff || self.crc.sum() != self.expected)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "the zip entry is damaged (its size or checksum does not match)",
            ));
        }
        Ok(n)
    }
}
