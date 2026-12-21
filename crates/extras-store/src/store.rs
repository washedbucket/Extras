//! A small key-value store in one file, written here in place of a database library. Every change is appended to
//! a log with a checksum; opening the file replays the log, and a record cut short by a crash is dropped, so the
//! store always opens to the last complete change. Keys are kept in order, so a range of them can be read.
//! Everything is held in memory, which suits settings, indexes and histories up to some hundreds of megabytes.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::ops::RangeBounds;
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"CSTORE01";
/// The value length that marks a removed key.
const REMOVED: u32 = u32::MAX;
const MAX_KEY: usize = 64 << 10;
const MAX_VALUE: usize = 256 << 20;

/// CRC-32 (the zlib polynomial), one bit at a time into a table built when the program is compiled.
const TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

fn checksum(parts: &[&[u8]]) -> u32 {
    let mut crc = !0u32;
    for byte in parts.iter().flat_map(|part| part.iter()) {
        crc = TABLE[((crc ^ *byte as u32) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}

pub struct Store {
    path: PathBuf,
    log: BufWriter<File>,
    entries: BTreeMap<Vec<u8>, Vec<u8>>,
    /// Bytes of the log that newer records have made useless.
    stale: u64,
    live: u64,
}

fn invalid(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

fn write_record(out: &mut impl Write, key: &[u8], value: Option<&[u8]>) -> io::Result<u64> {
    let lengths = [(key.len() as u32).to_le_bytes(), value.map_or(REMOVED, |v| v.len() as u32).to_le_bytes()].concat();
    let value = value.unwrap_or(&[]);
    out.write_all(&lengths)?;
    out.write_all(key)?;
    out.write_all(value)?;
    out.write_all(&checksum(&[&lengths, key, value]).to_le_bytes())?;
    Ok((lengths.len() + key.len() + value.len() + 4) as u64)
}

/// The next record of the log, or `None` at its end or at a record that is not whole.
fn read_record(input: &mut impl Read) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let mut lengths = [0u8; 8];
    input.read_exact(&mut lengths).ok()?;
    let key_len = u32::from_le_bytes([lengths[0], lengths[1], lengths[2], lengths[3]]) as usize;
    let value_len = u32::from_le_bytes([lengths[4], lengths[5], lengths[6], lengths[7]]);
    let removed = value_len == REMOVED;
    let value_len = if removed { 0 } else { value_len as usize };
    // Lengths are checked before anything is allocated, so a damaged record cannot ask for gigabytes.
    if key_len > MAX_KEY || value_len > MAX_VALUE {
        return None;
    }
    let (mut key, mut value, mut sum) = (vec![0; key_len], vec![0; value_len], [0u8; 4]);
    input.read_exact(&mut key).ok()?;
    input.read_exact(&mut value).ok()?;
    input.read_exact(&mut sum).ok()?;
    (u32::from_le_bytes(sum) == checksum(&[&lengths, &key, &value])).then(|| (key, (!removed).then_some(value)))
}

impl Store {
    /// Opens the store at `path`, creating it when it is missing.
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path)?;
        let mut entries = BTreeMap::new();
        let (mut good, mut stale) = (MAGIC.len() as u64, 0u64);
        if file.metadata()?.len() == 0 {
            file.write_all(MAGIC)?;
        } else {
            let mut reader = BufReader::new(&mut file);
            let mut magic = [0u8; 8];
            reader.read_exact(&mut magic).map_err(|_| invalid("not a Cascade store"))?;
            if &magic != MAGIC {
                return Err(invalid("not a Cascade store"));
            }
            while let Some((key, value)) = read_record(&mut reader) {
                let size = (12 + key.len() + value.as_ref().map_or(0, Vec::len)) as u64;
                let key_size = 12 + key.len() as u64;
                good += size;
                let old = match value {
                    Some(value) => entries.insert(key, value),
                    // A removal makes both itself and what it removed useless.
                    None => {
                        stale += size;
                        entries.remove(&key)
                    }
                };
                if let Some(old) = old {
                    stale += key_size + old.len() as u64;
                }
            }
            // Whatever follows the last whole record is a write a crash cut short.
            file.set_len(good)?;
        }
        file.seek(SeekFrom::Start(good))?;
        Ok(Self { path: path.to_path_buf(), log: BufWriter::new(file), entries, stale, live: good - stale })
    }

    pub fn get(&self, key: &[u8]) -> Option<&[u8]> {
        self.entries.get(key).map(Vec::as_slice)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The entries whose keys fall in `range`, in key order.
    pub fn range<'a>(
        &'a self,
        range: impl RangeBounds<Vec<u8>> + 'a,
    ) -> impl Iterator<Item = (&'a [u8], &'a [u8])> + 'a {
        self.entries.range(range).map(|(key, value)| (key.as_slice(), value.as_slice()))
    }

    pub fn put(&mut self, key: &[u8], value: &[u8]) -> io::Result<()> {
        if key.len() > MAX_KEY || value.len() > MAX_VALUE {
            return Err(invalid("the key or the value is too large"));
        }
        self.live += write_record(&mut self.log, key, Some(value))?;
        if let Some(old) = self.entries.insert(key.to_vec(), value.to_vec()) {
            self.retire(12 + key.len() as u64 + old.len() as u64);
        }
        Ok(())
    }

    /// Removes a key; true when it was there.
    pub fn remove(&mut self, key: &[u8]) -> io::Result<bool> {
        let Some(old) = self.entries.remove(key) else { return Ok(false) };
        self.stale += write_record(&mut self.log, key, None)?;
        self.retire(12 + key.len() as u64 + old.len() as u64);
        Ok(true)
    }

    fn retire(&mut self, bytes: u64) {
        self.live -= bytes;
        self.stale += bytes;
    }

    /// Hands every change so far to the disk. Changes made since the last call can be lost in a power cut;
    /// the ones before it cannot.
    pub fn sync(&mut self) -> io::Result<()> {
        self.log.flush()?;
        self.log.get_ref().sync_data()?;
        // The log is rewritten once more than half of it (and at least 1 MB) is useless.
        if self.stale > (1 << 20) && self.stale > self.live {
            self.compact()?;
        }
        Ok(())
    }

    /// Rewrites the file with only the entries that are still there, then swaps it in whole.
    pub fn compact(&mut self) -> io::Result<()> {
        let fresh = self.path.with_extension("compact");
        let mut out = BufWriter::new(File::create(&fresh)?);
        out.write_all(MAGIC)?;
        let mut live = MAGIC.len() as u64;
        for (key, value) in &self.entries {
            live += write_record(&mut out, key, Some(value))?;
        }
        let file = out.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&fresh, &self.path)?;
        let mut file = OpenOptions::new().read(true).write(true).open(&self.path)?;
        file.seek(SeekFrom::End(0))?;
        self.log = BufWriter::new(file);
        (self.live, self.stale) = (live, 0);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_changes_across_reopening_and_drops_a_torn_write() {
        let folder = crate::tmp::tempdir().unwrap();
        let path = folder.path().join("data.store");
        let mut store = Store::open(&path).unwrap();
        store.put(b"b", b"two").unwrap();
        store.put(b"a", b"one").unwrap();
        store.put(b"c", b"three").unwrap();
        store.put(b"b", b"second").unwrap();
        assert!(store.remove(b"c").unwrap() && !store.remove(b"missing").unwrap());
        store.sync().unwrap();
        drop(store);

        // A record cut short, as a crash in the middle of a write leaves it.
        let whole = std::fs::metadata(&path).unwrap().len();
        OpenOptions::new().append(true).open(&path).unwrap().write_all(&[5, 0, 0, 0, 9, 0, 0, 0, b'x']).unwrap();
        let mut store = Store::open(&path).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), whole);
        assert_eq!(store.range(..).collect::<Vec<_>>(), vec![(&b"a"[..], &b"one"[..]), (&b"b"[..], &b"second"[..])]);
        assert_eq!(store.range(b"b".to_vec()..).count(), 1);

        store.compact().unwrap();
        store.put(b"d", b"four").unwrap();
        store.sync().unwrap();
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!((store.len(), store.get(b"d"), store.get(b"c")), (3, Some(&b"four"[..]), None));
        assert_eq!(checksum(&[b"123456789"]), 0xcbf4_3926);
        assert!(Store::open(&folder.path().join("data.compact")).is_ok());
        std::fs::write(folder.path().join("other"), b"something else").unwrap();
        assert!(Store::open(&folder.path().join("other")).is_err());
    }
}
