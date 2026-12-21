//! Reading archives: the central directory (zip64 included) and stored or deflated entries, checked by CRC-32.

use crate::result::{ZipError, ZipResult, invalid};
use crate::{CompressionMethod, DateTime};
use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

const END: u32 = 0x0605_4b50;
const ZIP64_LOCATOR: u32 = 0x0706_4b50;
const ZIP64_END: u32 = 0x0606_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const LOCAL: u32 = 0x0403_4b50;

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().expect("four bytes"))
}

fn u64_at(b: &[u8], i: usize) -> u64 {
    u64::from_le_bytes(b[i..i + 8].try_into().expect("eight bytes"))
}

#[derive(Debug, Clone)]
pub(crate) struct Meta {
    name: String,
    name_raw: Vec<u8>,
    method: u16,
    flags: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    offset: u64,
    time: u16,
    date: u16,
    external: u32,
    made_by: u16,
    comment: String,
}

/// A ZIP archive opened for reading.
#[derive(Debug)]
pub struct ZipArchive<R> {
    reader: R,
    files: Vec<Meta>,
    names: HashMap<String, usize>,
    comment: Vec<u8>,
}

impl<R: Read + Seek> ZipArchive<R> {
    pub fn new(mut reader: R) -> ZipResult<ZipArchive<R>> {
        let length = reader.seek(SeekFrom::End(0))?;
        // The end record sits in the last 22 + 65535 bytes.
        let tail_len = length.min(22 + 65_535);
        reader.seek(SeekFrom::Start(length - tail_len))?;
        let mut tail = vec![0u8; tail_len as usize];
        reader.read_exact(&mut tail)?;
        let Some(end_at) = (0..tail.len().saturating_sub(21)).rev().find(|&i| u32_at(&tail, i) == END) else {
            return invalid("could not find the end of the central directory");
        };
        let end = &tail[end_at..];
        let comment_len = u16_at(end, 20) as usize;
        let comment = end.get(22..22 + comment_len).unwrap_or(&[]).to_vec();
        let mut count = u16_at(end, 10) as u64;
        let mut dir_size = u32_at(end, 12) as u64;
        let mut dir_offset = u32_at(end, 16) as u64;
        // A zip64 locator just before the end record points at the zip64 end record.
        let end_pos = length - tail_len + end_at as u64;
        if end_pos >= 20 {
            reader.seek(SeekFrom::Start(end_pos - 20))?;
            let mut loc = [0u8; 20];
            reader.read_exact(&mut loc)?;
            if u32_at(&loc, 0) == ZIP64_LOCATOR {
                let at = u64_at(&loc, 8);
                if at.checked_add(56).is_none_or(|e| e > length) {
                    return invalid("the zip64 end record lies outside the file");
                }
                reader.seek(SeekFrom::Start(at))?;
                let mut rec = [0u8; 56];
                reader.read_exact(&mut rec)?;
                if u32_at(&rec, 0) != ZIP64_END {
                    return invalid("the zip64 end record is corrupt");
                }
                count = u64_at(&rec, 32);
                dir_size = u64_at(&rec, 40);
                dir_offset = u64_at(&rec, 48);
            }
        }
        if dir_offset.checked_add(dir_size).is_none_or(|e| e > length) || count > dir_size / 46 + 1 {
            return invalid("the central directory lies outside the file");
        }
        reader.seek(SeekFrom::Start(dir_offset))?;
        let mut dir = vec![0u8; dir_size as usize];
        reader.read_exact(&mut dir)?;
        let mut files = Vec::with_capacity(count as usize);
        let mut at = 0usize;
        for _ in 0..count {
            if at + 46 > dir.len() || u32_at(&dir, at) != CENTRAL {
                return invalid("a central directory entry is corrupt");
            }
            let h = &dir[at..];
            let (name_len, extra_len, comment_len) =
                (u16_at(h, 28) as usize, u16_at(h, 30) as usize, u16_at(h, 32) as usize);
            if at + 46 + name_len + extra_len + comment_len > dir.len() {
                return invalid("a central directory entry runs past its end");
            }
            let flags = u16_at(h, 8);
            let name_raw = h[46..46 + name_len].to_vec();
            // Bit 11 marks UTF-8 names; others are code page 437, which matches UTF-8 for ASCII.
            let name = if flags & 0x0800 != 0 {
                String::from_utf8_lossy(&name_raw).into_owned()
            } else {
                name_raw.iter().map(|&b| if b < 0x80 { b as char } else { cp437(b) }).collect()
            };
            let mut meta = Meta {
                name,
                name_raw,
                method: u16_at(h, 10),
                flags,
                crc: u32_at(h, 16),
                compressed: u32_at(h, 20) as u64,
                size: u32_at(h, 24) as u64,
                offset: u32_at(h, 42) as u64,
                time: u16_at(h, 12),
                date: u16_at(h, 14),
                external: u32_at(h, 38),
                made_by: u16_at(h, 4),
                comment: String::from_utf8_lossy(
                    &h[46 + name_len + extra_len..46 + name_len + extra_len + comment_len],
                )
                .into_owned(),
            };
            // The zip64 extra field holds, in order, only the values whose 32-bit field is saturated.
            let mut extra = &h[46 + name_len..46 + name_len + extra_len];
            while extra.len() >= 4 {
                let (id, size) = (u16_at(extra, 0), u16_at(extra, 2) as usize);
                let body = &extra[4..(4 + size).min(extra.len())];
                if id == 1 {
                    let mut p = 0;
                    for field in [&mut meta.size, &mut meta.compressed, &mut meta.offset] {
                        if *field == 0xFFFF_FFFF && p + 8 <= body.len() {
                            *field = u64_at(body, p);
                            p += 8;
                        }
                    }
                }
                extra = &extra[(4 + size).min(extra.len())..];
            }
            files.push(meta);
            at += 46 + name_len + extra_len + comment_len;
        }
        let names = files.iter().enumerate().map(|(i, f)| (f.name.clone(), i)).collect();
        Ok(ZipArchive { reader, files, names, comment })
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn comment(&self) -> &[u8] {
        &self.comment
    }

    pub fn file_names(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|f| f.name.as_str())
    }

    pub fn index_for_name(&self, name: &str) -> Option<usize> {
        self.names.get(name).copied()
    }

    pub fn name_for_index(&self, index: usize) -> Option<&str> {
        self.files.get(index).map(|f| f.name.as_str())
    }

    pub fn into_inner(self) -> R {
        self.reader
    }

    pub fn by_name(&mut self, name: &str) -> ZipResult<ZipFile<'_>> {
        let i = self.index_for_name(name).ok_or(ZipError::FileNotFound)?;
        self.by_index(i)
    }

    /// Opens an entry. Deflated data is decoded whole on open and its CRC checked then.
    ///
    /// Current limit: entries are decoded into memory, not streamed; stream through a sliding window if archives with
    /// multi-gigabyte entries need reading here (cascade-base's reader already streams).
    pub fn by_index(&mut self, index: usize) -> ZipResult<ZipFile<'_>> {
        let meta = self.files.get(index).ok_or(ZipError::FileNotFound)?.clone();
        if meta.flags & 1 != 0 {
            return Err(ZipError::UnsupportedArchive("encrypted entries are not supported"));
        }
        self.reader.seek(SeekFrom::Start(meta.offset))?;
        let mut local = [0u8; 30];
        self.reader.read_exact(&mut local)?;
        if u32_at(&local, 0) != LOCAL {
            return invalid("a local file header is corrupt");
        }
        let skip = u16_at(&local, 26) as i64 + u16_at(&local, 28) as i64;
        self.reader.seek(SeekFrom::Current(skip))?;
        let mut raw = Vec::new();
        (&mut self.reader).take(meta.compressed).read_to_end(&mut raw)?;
        if (raw.len() as u64) < meta.compressed {
            return invalid("an entry is cut short");
        }
        let data = match CompressionMethod::from_u16(meta.method) {
            CompressionMethod::Stored => raw,
            CompressionMethod::Deflated => {
                crate::inflate::inflate(&raw, meta.size.min(usize::MAX as u64) as usize + 1)?
            }
            CompressionMethod::Unsupported(_) => {
                return Err(ZipError::UnsupportedArchive("compression method not supported"));
            }
        };
        if data.len() as u64 != meta.size || crate::crc32(&data) != meta.crc {
            return invalid("an entry failed its size or CRC-32 check");
        }
        Ok(ZipFile { meta, data: io::Cursor::new(data), _archive: std::marker::PhantomData })
    }

    /// Extracts every entry under `directory`, refusing names that would escape it.
    pub fn extract<P: AsRef<Path>>(&mut self, directory: P) -> ZipResult<()> {
        for i in 0..self.len() {
            let mut file = self.by_index(i)?;
            let Some(relative) = file.enclosed_name() else {
                return invalid("an entry name escapes the target directory");
            };
            let path = directory.as_ref().join(relative);
            if file.is_dir() {
                std::fs::create_dir_all(&path)?;
                continue;
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out = std::fs::File::create(&path)?;
            io::copy(&mut file, &mut out)?;
            #[cfg(unix)]
            if let Some(mode) = file.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode & 0o7777))?;
            }
        }
        Ok(())
    }
}

/// The upper half of code page 437, for old archives without the UTF-8 flag.
fn cp437(b: u8) -> char {
    const HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";
    HIGH.chars().nth((b - 0x80) as usize).unwrap_or('?')
}

/// One open entry; read it like a file.
#[derive(Debug)]
pub struct ZipFile<'a> {
    meta: Meta,
    data: io::Cursor<Vec<u8>>,
    _archive: std::marker::PhantomData<&'a mut ()>,
}

impl ZipFile<'_> {
    pub fn name(&self) -> &str {
        &self.meta.name
    }

    pub fn name_raw(&self) -> &[u8] {
        &self.meta.name_raw
    }

    /// The name as a relative path, or `None` when it is absolute or climbs out with `..`.
    pub fn enclosed_name(&self) -> Option<PathBuf> {
        if self.meta.name.contains('\0') {
            return None;
        }
        let path = Path::new(&self.meta.name);
        let mut depth = 0i32;
        for c in path.components() {
            match c {
                Component::Prefix(_) | Component::RootDir => return None,
                Component::ParentDir => {
                    depth -= 1;
                    if depth < 0 {
                        return None;
                    }
                }
                Component::Normal(_) => depth += 1,
                Component::CurDir => {}
            }
        }
        Some(path.to_path_buf())
    }

    pub fn comment(&self) -> &str {
        &self.meta.comment
    }

    pub fn compression(&self) -> CompressionMethod {
        CompressionMethod::from_u16(self.meta.method)
    }

    pub fn compressed_size(&self) -> u64 {
        self.meta.compressed
    }

    pub fn size(&self) -> u64 {
        self.meta.size
    }

    pub fn last_modified(&self) -> Option<DateTime> {
        Some(DateTime::from_msdos(self.meta.date, self.meta.time))
    }

    pub fn is_dir(&self) -> bool {
        self.meta.name.ends_with('/') || self.meta.name.ends_with('\\')
    }

    pub fn is_file(&self) -> bool {
        !self.is_dir()
    }

    pub fn unix_mode(&self) -> Option<u32> {
        // Only archives made on Unix (host 3) carry a mode in the upper half of the external attributes.
        if self.meta.made_by >> 8 == 3 && self.meta.external >> 16 != 0 { Some(self.meta.external >> 16) } else { None }
    }

    pub fn crc32(&self) -> u32 {
        self.meta.crc
    }

    pub fn data_start(&self) -> u64 {
        self.meta.offset
    }

    pub fn header_start(&self) -> u64 {
        self.meta.offset
    }
}

impl Read for ZipFile<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.data.read(buf)
    }
}
