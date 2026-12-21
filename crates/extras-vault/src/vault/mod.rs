//! The vault: a master key kept with Windows data protection or in an owner-only file, sealing and opening data with
//! ChaCha20-Poly1305 under keys derived per purpose and record, key rotation, and recovery files protected with
//! Argon2id.

pub mod at_rest;
pub mod log;

use crate::zeroize::Zeroizing;
use anyhow::{Context, Result, anyhow, bail, ensure};
use clap::Subcommand;
use serde::Serialize;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const KEY_BYTES: usize = 32;
const NONCE_BYTES: usize = 24;
const TAG_BYTES: usize = 16;
const WRAPPED_BYTES: usize = NONCE_BYTES + KEY_BYTES + TAG_BYTES;
/// Records sealed under a rotating data key. The header carries the random generation the data key
/// was derived from (with the root key), and the record key is wrapped without the record's purpose
/// and id, so rotation can rewrap it without knowing them.
const BOX_MAGIC: &[u8; 8] = b"CASCBOX1";
const GENERATION_BYTES: usize = 16;
const BOX_HEADER: usize = 8 + GENERATION_BYTES + WRAPPED_BYTES;
const BOX_KEY_DOMAIN: &[u8] = b"cascade-vault-v2/record-key";
const DATA_KEY_DOMAIN: &[u8] = b"cascade-vault-v2/data-key";
const KEY_MAGIC: &[u8; 8] = b"CASCKEY1";
const RECOVERY_MAGIC: &[u8; 8] = b"CASCREC1";
const SCHEME_DPAPI: u8 = 1;
const SCHEME_FILE: u8 = 2;
const DOMAIN: &str = "cascade-vault-v1";
const RECOVERY_DOMAIN: &str = "cascade-recovery-v1";
const SALT_BYTES: usize = 16;
const ARGON_MEMORY_KIB: u32 = 64 * 1024;
const ARGON_ITERATIONS: u32 = 3;
const ARGON_LANES: u32 = 1;
const MIN_PASSPHRASE_CHARS: usize = 12;
pub const MAX_SEALED_BYTES: u64 = 256 << 20;
const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;

pub type SecretKey = Zeroizing<[u8; KEY_BYTES]>;

pub fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0u8; N];
    crate::random::fill(&mut bytes).map_err(|error| anyhow!("the operating system random source failed: {error}"))?;
    Ok(bytes)
}

fn random_key() -> Result<SecretKey> {
    let mut key = Zeroizing::new([0u8; KEY_BYTES]);
    crate::random::fill(key.as_mut()).map_err(|error| anyhow!("the operating system random source failed: {error}"))?;
    Ok(key)
}

fn seal_with(key: &[u8; KEY_BYTES], plaintext: &[u8], associated: &[u8]) -> Result<Vec<u8>> {
    let nonce = random_bytes::<NONCE_BYTES>()?;
    let mut out = Vec::with_capacity(NONCE_BYTES + plaintext.len() + TAG_BYTES);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(plaintext);
    let tag = crate::chacha::xseal_in_place(key, &nonce, associated, &mut out[NONCE_BYTES..]);
    out.extend_from_slice(&tag);
    Ok(out)
}

fn open_with(key: &[u8; KEY_BYTES], sealed: &[u8], associated: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    ensure!(sealed.len() >= NONCE_BYTES + TAG_BYTES, "encrypted record is truncated");
    let (nonce, body) = sealed.split_at(NONCE_BYTES);
    let (ciphertext, tag) = body.split_at(body.len() - TAG_BYTES);
    let mut plaintext = Zeroizing::new(ciphertext.to_vec());
    let nonce: &[u8; NONCE_BYTES] = nonce.try_into()?;
    ensure!(
        crate::chacha::xopen_in_place(key, nonce, associated, &mut plaintext, tag),
        "encrypted record failed authentication: it was modified, truncated, or sealed under a different key"
    );
    Ok(plaintext)
}

fn binding(purpose: &str, id: &str, part: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(DOMAIN.len() + purpose.len() + id.len() + part.len() + 3);
    for (index, piece) in [DOMAIN, purpose, id, part].iter().enumerate() {
        if index > 0 {
            out.push(0);
        }
        out.extend_from_slice(piece.as_bytes());
    }
    out
}

fn check_label(label: &str) -> Result<()> {
    ensure!(!label.is_empty() && label.len() <= 128 && !label.as_bytes().contains(&0), "invalid vault record label");
    Ok(())
}

pub fn seal(master: &[u8; KEY_BYTES], purpose: &str, id: &str, plaintext: &[u8]) -> Result<Vec<u8>> {
    check_label(purpose)?;
    check_label(id)?;
    ensure!((plaintext.len() as u64) < MAX_SEALED_BYTES, "record of {} bytes exceeds the vault limit", plaintext.len());
    // `master` is normally the current data key from `master_key`; any other key is used as a root.
    let (generation, wrapping) = match generation_of(master) {
        Some(generation) => (generation, Zeroizing::new(*master)),
        None => {
            let generation = random_bytes::<GENERATION_BYTES>()?;
            (generation, data_key(master, &generation))
        }
    };
    let record_key = random_key()?;
    let wrapped = seal_with(&wrapping, record_key.as_ref(), BOX_KEY_DOMAIN)?;
    let body = seal_with(&record_key, plaintext, &binding(purpose, id, "data"))?;
    let mut out = Vec::with_capacity(BOX_HEADER + body.len());
    out.extend_from_slice(BOX_MAGIC);
    out.extend_from_slice(&generation);
    out.extend_from_slice(&wrapped);
    out.extend_from_slice(&body);
    Ok(out)
}

/// Opens a record sealed by `seal`, whichever data key generation sealed it: the data key is derived
/// again from the workspace's root key and the generation in the record's header.
pub fn open(master: &[u8; KEY_BYTES], purpose: &str, id: &str, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    check_label(purpose)?;
    check_label(id)?;
    let root = root_of(master);
    if sealed.starts_with(BOX_MAGIC) {
        ensure!(sealed.len() >= BOX_HEADER + NONCE_BYTES + TAG_BYTES, "encrypted record is truncated");
        let generation: [u8; GENERATION_BYTES] =
            sealed[BOX_MAGIC.len()..BOX_MAGIC.len() + GENERATION_BYTES].try_into().expect("generation");
        let record_key =
            unwrap_record_key(&data_key(&root, &generation), &sealed[BOX_MAGIC.len() + GENERATION_BYTES..BOX_HEADER])?;
        return open_with(&record_key, &sealed[BOX_HEADER..], &binding(purpose, id, "data"));
    }
    bail!("file is not a Cascade encrypted record")
}

pub fn is_sealed(bytes: &[u8]) -> bool {
    bytes.starts_with(BOX_MAGIC)
}

fn unwrap_record_key(wrapping: &[u8; KEY_BYTES], wrapped: &[u8]) -> Result<SecretKey> {
    let unwrapped = open_with(wrapping, wrapped, BOX_KEY_DOMAIN)?;
    ensure!(unwrapped.len() == KEY_BYTES, "encrypted record carries a malformed key");
    let mut record_key = Zeroizing::new([0u8; KEY_BYTES]);
    record_key.copy_from_slice(&unwrapped);
    Ok(record_key)
}

/// The data key of one generation: a keyed hash of the root key and the random generation.
fn data_key(root: &[u8; KEY_BYTES], generation: &[u8; GENERATION_BYTES]) -> SecretKey {
    use crate::sha2::{Digest, Sha256};
    let digest = Sha256::new().chain_update(DATA_KEY_DOMAIN).chain_update(root).chain_update(generation).finalize();
    let mut key = Zeroizing::new([0u8; KEY_BYTES]);
    key.copy_from_slice(&digest);
    key
}

fn key_id(key: &[u8; KEY_BYTES]) -> String {
    use crate::sha2::{Digest, Sha256};
    let digest = Sha256::new().chain_update(b"cascade-vault-key-id").chain_update(key).finalize();
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

pub fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let length = std::fs::metadata(path).with_context(|| format!("cannot read {}", path.display()))?.len();
    ensure!(length <= limit, "{} is {length} bytes, above the {limit} byte limit", path.display());
    Ok(std::fs::read(path)?)
}

fn vault_dir(workspace: &Path) -> PathBuf {
    workspace.join(".cascade").join("vault")
}

fn key_path(workspace: &Path) -> PathBuf {
    vault_dir(workspace).join("master.key")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Protection {
    WindowsDataProtection,
    OwnerOnlyFile,
}

impl Protection {
    fn scheme(self) -> u8 {
        match self {
            Self::WindowsDataProtection => SCHEME_DPAPI,
            Self::OwnerOnlyFile => SCHEME_FILE,
        }
    }

    fn native() -> Self {
        if cfg!(target_os = "windows") { Self::WindowsDataProtection } else { Self::OwnerOnlyFile }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use crate::zeroize::Zeroizing;
    use anyhow::{Result, bail};
    use std::ffi::c_void;

    #[repr(C)]
    struct Blob {
        size: u32,
        data: *mut u8,
    }

    const UI_FORBIDDEN: u32 = 0x1;
    const ENTROPY: &[u8] = b"cascade-vault-master-key-v1";

    #[link(name = "crypt32")]
    unsafe extern "system" {
        fn CryptProtectData(
            input: *const Blob,
            description: *const u16,
            entropy: *const Blob,
            reserved: *const c_void,
            prompt: *const c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
        fn CryptUnprotectData(
            input: *const Blob,
            description: *mut *mut u16,
            entropy: *const Blob,
            reserved: *const c_void,
            prompt: *const c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
    }

    fn blob(bytes: &[u8]) -> Blob {
        Blob { size: bytes.len() as u32, data: bytes.as_ptr() as *mut u8 }
    }

    fn take(output: Blob) -> Zeroizing<Vec<u8>> {
        let mut copy = Zeroizing::new(Vec::with_capacity(output.size as usize));
        unsafe {
            let bytes = std::slice::from_raw_parts_mut(output.data, output.size as usize);
            copy.extend_from_slice(bytes);
            bytes.fill(0);
            LocalFree(output.data as *mut c_void);
        }
        copy
    }

    pub fn protect(secret: &[u8]) -> Result<Vec<u8>> {
        let input = blob(secret);
        let entropy = blob(ENTROPY);
        let mut output = Blob { size: 0, data: std::ptr::null_mut() };
        let ok = unsafe {
            CryptProtectData(
                &input,
                std::ptr::null(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.data.is_null() {
            bail!("Windows data protection refused to protect the vault key: {}", std::io::Error::last_os_error());
        }
        Ok(take(output).to_vec())
    }

    pub fn unprotect(protected: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let input = blob(protected);
        let entropy = blob(ENTROPY);
        let mut output = Blob { size: 0, data: std::ptr::null_mut() };
        let ok = unsafe {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 || output.data.is_null() {
            bail!(
                "Windows data protection could not open the vault key; it belongs to a different Windows account or machine, restore it with `cascade vault restore`: {}",
                std::io::Error::last_os_error()
            );
        }
        Ok(take(output))
    }
}

#[cfg(not(target_os = "windows"))]
mod platform {
    use crate::zeroize::Zeroizing;
    use anyhow::{Result, bail};

    pub fn protect(_secret: &[u8]) -> Result<Vec<u8>> {
        bail!("Windows data protection is not available on this platform")
    }

    pub fn unprotect(_protected: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        bail!("this vault key was protected with Windows data protection; restore it with `cascade vault restore`")
    }
}

fn encode_key(key: &[u8; KEY_BYTES], protection: Protection) -> Result<Vec<u8>> {
    let payload = match protection {
        Protection::WindowsDataProtection => platform::protect(key)?,
        Protection::OwnerOnlyFile => key.to_vec(),
    };
    let mut out = Vec::with_capacity(KEY_MAGIC.len() + 1 + payload.len());
    out.extend_from_slice(KEY_MAGIC);
    out.push(protection.scheme());
    out.extend_from_slice(&payload);
    Ok(out)
}

fn decode_key(bytes: &[u8]) -> Result<(SecretKey, Protection)> {
    ensure!(bytes.len() > KEY_MAGIC.len() && &bytes[..KEY_MAGIC.len()] == KEY_MAGIC, "vault key file is malformed");
    let payload = &bytes[KEY_MAGIC.len() + 1..];
    let (secret, protection) = match bytes[KEY_MAGIC.len()] {
        SCHEME_DPAPI => (platform::unprotect(payload)?, Protection::WindowsDataProtection),
        SCHEME_FILE => (Zeroizing::new(payload.to_vec()), Protection::OwnerOnlyFile),
        other => bail!("vault key file uses unknown protection scheme {other}"),
    };
    ensure!(secret.len() == KEY_BYTES, "vault key has the wrong length");
    let mut key = Zeroizing::new([0u8; KEY_BYTES]);
    key.copy_from_slice(&secret);
    Ok((key, protection))
}

fn write_new_file(path: &Path, bytes: &[u8]) -> Result<bool> {
    let parent = path.parent().context("vault path has no parent")?;
    std::fs::create_dir_all(parent)?;
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".{}.{}.{serial}.tmp",
        path.file_name().and_then(|x| x.to_str()).unwrap_or("vault"),
        if cfg!(target_arch = "wasm32") { 0 } else { std::process::id() }
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> Result<bool> {
        let mut file = options.open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        match publish(&temporary, path) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(error) => Err(error.into()),
        }
    })();
    let _ = std::fs::remove_file(&temporary);
    result
}

#[cfg(not(target_os = "android"))]
fn publish(temporary: &Path, path: &Path) -> std::io::Result<()> {
    std::fs::hard_link(temporary, path)
}

#[cfg(target_os = "android")]
fn publish(temporary: &Path, path: &Path) -> std::io::Result<()> {
    if path.exists() {
        return Err(std::io::ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(temporary, path)
}

static CACHE: Mutex<Option<(PathBuf, [u8; KEY_BYTES])>> = Mutex::new(None);

fn cached(path: &Path) -> Option<SecretKey> {
    let guard = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    guard.as_ref().filter(|(cached, _)| cached == path).map(|(_, key)| Zeroizing::new(*key))
}

fn remember(path: &Path, key: &[u8; KEY_BYTES]) {
    let mut guard = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((_, old)) = guard.as_mut() {
        crate::zeroize::Zeroize::zeroize(old);
    }
    *guard = Some((path.to_path_buf(), *key));
}

fn load_existing(path: &Path) -> Result<Option<SecretKey>> {
    if !path.exists() {
        return Ok(None);
    }
    let bytes = read_bounded(path, MAX_KEY_FILE_BYTES)?;
    let (key, _) = decode_key(&bytes).with_context(|| format!("cannot open the vault key at {}", path.display()))?;
    Ok(Some(key))
}

/// The current data generation of each workspace opened by this process. It is random and lives only
/// in memory: every start of Cascade begins a new one, and `rotate` replaces it.
struct Current {
    key_path: PathBuf,
    root: [u8; KEY_BYTES],
    generation: [u8; GENERATION_BYTES],
    data: [u8; KEY_BYTES],
}

static CURRENT: Mutex<Vec<Current>> = Mutex::new(Vec::new());

fn current_lock() -> std::sync::MutexGuard<'static, Vec<Current>> {
    CURRENT.lock().unwrap_or_else(|error| error.into_inner())
}

fn generation_of(data: &[u8; KEY_BYTES]) -> Option<[u8; GENERATION_BYTES]> {
    current_lock().iter().find(|c| c.data == *data).map(|c| c.generation)
}

/// The root key behind a data key handed out by `master_key`; any other key is taken as a root itself.
fn root_of(key: &[u8; KEY_BYTES]) -> SecretKey {
    Zeroizing::new(current_lock().iter().find(|c| c.data == *key).map(|c| c.root).unwrap_or(*key))
}

fn start_generation(workspace: &Path, root: &[u8; KEY_BYTES]) -> Result<SecretKey> {
    let generation = random_bytes::<GENERATION_BYTES>()?;
    let data = data_key(root, &generation);
    let key_path = key_path(workspace);
    let mut current = current_lock();
    for old in current.iter_mut().filter(|c| c.key_path == key_path) {
        crate::zeroize::Zeroize::zeroize(&mut old.data);
        crate::zeroize::Zeroize::zeroize(&mut old.root);
    }
    current.retain(|c| c.key_path != key_path);
    current.push(Current { key_path, root: *root, generation, data: *data });
    Ok(data)
}

/// The key records are sealed with: the data key of the workspace's current generation. It changes
/// with every start of Cascade and every `rotate`, and is derived from the root key below.
pub fn master_key(workspace: &Path) -> Result<SecretKey> {
    let root = root_key(workspace)?;
    let key_path = key_path(workspace);
    if let Some(c) = current_lock().iter().find(|c| c.key_path == key_path && c.root == *root) {
        return Ok(Zeroizing::new(c.data));
    }
    start_generation(workspace, &root)
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Rotation {
    pub key_id: String,
    pub rewrapped: usize,
    pub failed: Vec<String>,
}

fn walk(root: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => walk(&path, out),
            Ok(t) if t.is_file() => out.push(path),
            _ => {}
        }
    }
}

/// Starts a fresh random data generation and rewraps every record under `<workspace>/.cascade` and the
/// extra folders to it (only each file's header changes). Cascade runs this when it opens and when it
/// closes, so the data key held in memory during one run opens nothing written after it. A record a
/// rotation could not rewrap keeps its old generation and still opens.
pub fn rotate(workspace: &Path, extra: &[PathBuf]) -> Result<Rotation> {
    let root = root_key(workspace)?;
    let fresh = start_generation(workspace, &root)?;
    let generation = generation_of(&fresh).expect("the generation was just started");
    let mut report = Rotation { key_id: key_id(&fresh), ..Default::default() };
    let mut files = Vec::new();
    walk(&workspace.join(".cascade"), &mut files);
    for folder in extra {
        walk(folder, &mut files);
    }
    for path in files {
        let mut head = vec![0u8; BOX_HEADER];
        let read = std::fs::File::open(&path).and_then(|mut file| std::io::Read::read_exact(&mut file, &mut head));
        if read.is_err() || !head.starts_with(BOX_MAGIC) {
            continue;
        }
        let result = (|| -> Result<()> {
            let mut bytes = std::fs::read(&path)?;
            let old: [u8; GENERATION_BYTES] =
                bytes[BOX_MAGIC.len()..BOX_MAGIC.len() + GENERATION_BYTES].try_into().expect("generation");
            let record =
                unwrap_record_key(&data_key(&root, &old), &bytes[BOX_MAGIC.len() + GENERATION_BYTES..BOX_HEADER])?;
            let wrapped = seal_with(&fresh, record.as_ref(), BOX_KEY_DOMAIN)?;
            bytes[BOX_MAGIC.len()..BOX_MAGIC.len() + GENERATION_BYTES].copy_from_slice(&generation);
            bytes[BOX_MAGIC.len() + GENERATION_BYTES..BOX_HEADER].copy_from_slice(&wrapped);
            crate::fs::write_atomic(&path, &bytes)
        })();
        match result {
            Ok(()) => report.rewrapped += 1,
            Err(error) => report.failed.push(format!("{}: {error:#}", path.display())),
        }
    }
    Ok(report)
}

/// The workspace's long-lived root key: protected by the operating system and never rotated. Data keys
/// are derived from it, and records from before rotation are sealed under it. Recovery files carry it.
fn root_key(workspace: &Path) -> Result<SecretKey> {
    let path = key_path(workspace);
    if let Some(key) = cached(&path) {
        return Ok(key);
    }
    if let Some(key) = load_existing(&path)? {
        remember(&path, &key);
        return Ok(key);
    }
    let key = random_key()?;
    let encoded = encode_key(&key, Protection::native())?;
    if !write_new_file(&path, &encoded)? {
        let existing = load_existing(&path)?.context("vault key disappeared while it was being created")?;
        remember(&path, &existing);
        return Ok(existing);
    }
    let reread = load_existing(&path)?.context("vault key could not be read back after creation")?;
    ensure!(reread.as_ref() == key.as_ref(), "vault key read back differently from what was written");
    remember(&path, &key);
    Ok(key)
}

fn passphrase(variable: &str) -> Result<Zeroizing<String>> {
    let well_formed = !variable.is_empty()
        && variable.len() <= 64
        && variable.as_bytes()[0].is_ascii_alphabetic()
        && variable.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    ensure!(well_formed, "passphrase environment variable must be an identifier");
    let value =
        Zeroizing::new(std::env::var(variable).with_context(|| format!("environment variable {variable} is not set"))?);
    ensure!(
        value.chars().count() >= MIN_PASSPHRASE_CHARS,
        "recovery passphrase must be at least {MIN_PASSPHRASE_CHARS} characters"
    );
    Ok(value)
}

fn stretch(secret: &str, salt: &[u8], memory: u32, iterations: u32, lanes: u32) -> Result<SecretKey> {
    ensure!(
        (8 * 1024..=1024 * 1024).contains(&memory) && (1..=16).contains(&iterations) && (1..=8).contains(&lanes),
        "recovery file declares unsafe key stretching parameters"
    );
    ensure!(salt.len() >= 8, "recovery file salt is too short");
    let mut key = Zeroizing::new([0u8; KEY_BYTES]);
    crate::argon2::argon2id(secret.as_bytes(), salt, memory, iterations, lanes, key.as_mut());
    Ok(key)
}

pub fn export_recovery(workspace: &Path, passphrase_value: &str) -> Result<Vec<u8>> {
    ensure!(
        passphrase_value.chars().count() >= MIN_PASSPHRASE_CHARS,
        "recovery passphrase must be at least {MIN_PASSPHRASE_CHARS} characters"
    );
    let master = root_key(workspace)?;
    let salt = random_bytes::<SALT_BYTES>()?;
    let wrapping = stretch(passphrase_value, &salt, ARGON_MEMORY_KIB, ARGON_ITERATIONS, ARGON_LANES)?;
    let sealed = seal_with(&wrapping, master.as_ref(), RECOVERY_DOMAIN.as_bytes())?;
    let mut out = Vec::with_capacity(RECOVERY_MAGIC.len() + SALT_BYTES + 12 + sealed.len());
    out.extend_from_slice(RECOVERY_MAGIC);
    out.extend_from_slice(&salt);
    for value in [ARGON_MEMORY_KIB, ARGON_ITERATIONS, ARGON_LANES] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(&sealed);
    Ok(out)
}

pub fn import_recovery(workspace: &Path, recovery: &[u8], passphrase_value: &str) -> Result<RestoreOutcome> {
    let header = RECOVERY_MAGIC.len() + SALT_BYTES + 12;
    ensure!(recovery.len() >= header + NONCE_BYTES + KEY_BYTES + TAG_BYTES, "recovery file is truncated");
    ensure!(&recovery[..RECOVERY_MAGIC.len()] == RECOVERY_MAGIC, "file is not a Cascade recovery file");
    let salt = &recovery[RECOVERY_MAGIC.len()..RECOVERY_MAGIC.len() + SALT_BYTES];
    let number = |index: usize| {
        let start = RECOVERY_MAGIC.len() + SALT_BYTES + index * 4;
        u32::from_le_bytes(recovery[start..start + 4].try_into().expect("four bytes"))
    };
    let wrapping = stretch(passphrase_value, salt, number(0), number(1), number(2))?;
    let secret = open_with(&wrapping, &recovery[header..], RECOVERY_DOMAIN.as_bytes())
        .map_err(|_| anyhow!("recovery passphrase is wrong or the recovery file was modified"))?;
    ensure!(secret.len() == KEY_BYTES, "recovery file carries a malformed key");
    let mut key = Zeroizing::new([0u8; KEY_BYTES]);
    key.copy_from_slice(&secret);
    let path = key_path(workspace);
    if path.exists() {
        return match load_existing(&path) {
            Ok(Some(existing)) if existing.as_ref() == key.as_ref() => Ok(RestoreOutcome::AlreadyPresent),
            Ok(_) => bail!(
                "a different vault key already exists at {}; move it aside explicitly before restoring",
                path.display()
            ),
            Err(_) => bail!(
                "an unreadable vault key exists at {}; move it aside explicitly before restoring, it is never overwritten automatically",
                path.display()
            ),
        };
    }
    let encoded = encode_key(&key, Protection::native())?;
    ensure!(write_new_file(&path, &encoded)?, "a vault key appeared at {} during the restore", path.display());
    remember(&path, &key);
    Ok(RestoreOutcome::Restored)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreOutcome {
    Restored,
    AlreadyPresent,
}

#[derive(Debug, Serialize)]
pub struct VaultStatus {
    pub key_present: bool,
    pub protection: Option<Protection>,
    pub cipher: &'static str,
    pub record_keys: &'static str,
    pub recovery_stretching: String,
}

pub fn status(workspace: &Path) -> Result<VaultStatus> {
    let path = key_path(workspace);
    let protection = if path.exists() { Some(decode_key(&read_bounded(&path, MAX_KEY_FILE_BYTES)?)?.1) } else { None };
    Ok(VaultStatus {
        key_present: protection.is_some(),
        protection,
        cipher: "XChaCha20-Poly1305",
        record_keys: "a fresh random 256-bit key per record on every save, wrapped by the current data key; the data key is a new random generation on every start and exit of Cascade, derived from the root key",
        recovery_stretching: format!(
            "Argon2id, {} MiB, {ARGON_ITERATIONS} iterations, {ARGON_LANES} lane",
            ARGON_MEMORY_KIB / 1024
        ),
    })
}

#[derive(Subcommand, Debug)]
pub enum VaultCommand {
    Status,
    /// Starts a fresh data key and rewraps every encrypted record to it (Cascade does this on every start and exit).
    ///
    /// Android refuses hard links inside app storage, so there `publish` checks that the key file is absent and renames the temporary file into place. Other systems keep the hard link, which cannot replace an existing key.
    #[doc = " Starts a fresh data key and rewraps every encrypted record to it (Cascade does this on every start and exit)."]
    Rotate,
    Backup {
        #[arg(long)]
        out: PathBuf,
        #[arg(long)]
        passphrase_env: String,
    },
    Restore {
        #[arg(long)]
        from: PathBuf,
        #[arg(long)]
        passphrase_env: String,
    },
}

pub async fn handle(workspace: &Path, command: VaultCommand) -> Result<()> {
    match command {
        VaultCommand::Status => println!("{}", serde_json::to_string_pretty(&status(workspace)?)?),
        VaultCommand::Rotate => println!(
            "{}",
            serde_json::to_string_pretty(&rotate(workspace, &[workspace.join("notes"), workspace.join("projects")])?)?
        ),
        VaultCommand::Backup { out, passphrase_env } => {
            let secret = passphrase(&passphrase_env)?;
            let bytes = export_recovery(workspace, &secret)?;
            ensure!(
                write_new_file(&out, &bytes)?,
                "{} already exists; recovery files are never overwritten",
                out.display()
            );
            println!("recovery file written to {}", out.display());
        }
        VaultCommand::Restore { from, passphrase_env } => {
            let secret = passphrase(&passphrase_env)?;
            let bytes = read_bounded(&from, MAX_KEY_FILE_BYTES)?;
            match import_recovery(workspace, &bytes, &secret)? {
                RestoreOutcome::Restored => println!("vault key restored"),
                RestoreOutcome::AlreadyPresent => println!("vault key already present and identical"),
            }
        }
    }
    Ok(())
}
