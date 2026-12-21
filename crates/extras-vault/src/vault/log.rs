//! An append-only log of sealed records: each record is encrypted on its own, so appending never rewrites the file, and
//! the log is cut from the front when it grows past its limit.

use anyhow::{Result, ensure};
use serde::{Serialize, de::DeserializeOwned};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub struct Log<'a> {
    pub workspace: &'a Path,
    pub path: PathBuf,
    pub purpose: &'a str,
    pub id: &'a str,
    pub max_record: usize,
    pub max_file: u64,
}

impl Log<'_> {
    pub fn append<T: Serialize>(&self, record: &T) -> Result<()> {
        let plain = crate::zeroize::Zeroizing::new(serde_json::to_vec(record)?);
        ensure!(plain.len() <= self.max_record, "a log record cannot exceed {} bytes", self.max_record);
        let key = super::master_key(self.workspace)?;
        let sealed = super::seal(&key, self.purpose, self.id, &plain)?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut frame = Vec::with_capacity(4 + sealed.len());
        frame.extend_from_slice(&(sealed.len() as u32).to_le_bytes());
        frame.extend_from_slice(&sealed);
        let mut file = OpenOptions::new().create(true).append(true).open(&self.path)?;
        file.write_all(&frame)?;
        file.sync_data()?;
        Ok(())
    }

    pub fn read<T: DeserializeOwned>(&self, mut keep: impl FnMut(&T) -> bool, limit: usize) -> Result<Vec<T>> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        ensure!(
            fs::metadata(&self.path)?.len() <= self.max_file,
            "the log at {} is larger than the safety limit",
            self.path.display()
        );
        let mut file = fs::File::open(&self.path)?;
        let key = super::master_key(self.workspace)?;
        let mut out = Vec::new();
        loop {
            let mut header = [0u8; 4];
            match file.read_exact(&mut header) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(error) => return Err(error.into()),
            }
            let length = u32::from_le_bytes(header) as usize;
            if length == 0 || length > self.max_record * 2 {
                break;
            }
            let mut sealed = vec![0u8; length];
            if file.read_exact(&mut sealed).is_err() {
                break;
            }
            let Ok(plain) = super::open(&key, self.purpose, self.id, &sealed) else { continue };
            let Ok(record) = serde_json::from_slice::<T>(&plain) else { continue };
            if keep(&record) {
                out.push(record);
            }
            if out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }
}
