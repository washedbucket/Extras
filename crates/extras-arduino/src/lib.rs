//! The C interface of the bare-metal crates, declared in `include/ExtrasCascade.h`. On a board (`target_os =
//! "none"`) it brings the allocator and panic handler a program without an operating system needs; on a computer it
//! builds as an ordinary library so the workspace checks cover it.

#![cfg_attr(target_os = "none", no_std)]

use core::slice;
use extras_sha2::sha2::{Digest, Sha256, Sha512};

/// The bytes behind a C pointer; a null or empty one is no bytes.
///
/// # Safety
/// `data` must point at `len` readable bytes unless `len` is 0.
unsafe fn bytes<'a>(data: *const u8, len: usize) -> &'a [u8] {
    if data.is_null() || len == 0 {
        &[]
    } else {
        // SAFETY: the caller's promise above.
        unsafe { slice::from_raw_parts(data, len) }
    }
}

/// # Safety
/// `out` must have room for the whole array.
unsafe fn give<const N: usize>(out: *mut u8, value: [u8; N]) {
    // SAFETY: the caller's promise above; byte writes need no alignment.
    unsafe { out.cast::<[u8; N]>().write(value) }
}

/// # Safety
/// `data` must hold `len` bytes and `out` 32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn extras_sha256(data: *const u8, len: usize, out: *mut u8) {
    let mut hash = Sha256::new();
    // SAFETY: the caller's promise above.
    unsafe {
        hash.update(bytes(data, len));
        give::<32>(out, hash.finalize().as_ref().try_into().unwrap_or([0; 32]));
    }
}

/// # Safety
/// `data` must hold `len` bytes and `out` 64.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn extras_sha512(data: *const u8, len: usize, out: *mut u8) {
    let mut hash = Sha512::new();
    // SAFETY: the caller's promise above.
    unsafe {
        hash.update(bytes(data, len));
        give::<64>(out, hash.finalize().as_ref().try_into().unwrap_or([0; 64]));
    }
}

/// # Safety
/// `data` must hold `len` bytes and `out` 64.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn extras_blake2b_512(data: *const u8, len: usize, out: *mut u8) {
    // SAFETY: the caller's promise above.
    unsafe { give(out, extras_blake2b::blake2b::blake2b_512(bytes(data, len))) }
}

/// # Safety
/// `data` must hold `len` bytes and `out` 32.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn extras_keccak256(data: *const u8, len: usize, out: *mut u8) {
    // SAFETY: the caller's promise above.
    unsafe { give(out, spongehash::keccak::keccak256(bytes(data, len))) }
}

/// # Safety
/// `secret` and `out` must hold 32 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn extras_x25519_public(secret: *const u8, out: *mut u8) {
    // SAFETY: the caller's promise above.
    unsafe { give(out, extras_x25519::x25519::public_key(&*secret.cast())) }
}

/// Returns 0 and writes nothing when the other side's key gives no secret.
///
/// # Safety
/// `secret`, `public` and `out` must hold 32 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn extras_x25519_shared(secret: *const u8, public: *const u8, out: *mut u8) -> i32 {
    // SAFETY: the caller's promise above.
    unsafe {
        match extras_x25519::x25519::multiply_point(&*secret.cast(), &*public.cast()) {
            Some(shared) => {
                give(out, shared);
                1
            }
            None => 0,
        }
    }
}

/// # Safety
/// `seed` and `out` must hold 32 bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn extras_ed25519_public(seed: *const u8, out: *mut u8) {
    // SAFETY: the caller's promise above.
    unsafe { give(out, extras_ed25519::ed25519::public_key(&*seed.cast())) }
}

/// # Safety
/// `seed` must hold 32 bytes, `message` `len` bytes and `out` 64.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn extras_ed25519_sign(seed: *const u8, message: *const u8, len: usize, out: *mut u8) {
    // SAFETY: the caller's promise above.
    unsafe { give(out, extras_ed25519::ed25519::sign(&*seed.cast(), bytes(message, len))) }
}

/// Returns 1 when `signature` is the key's signature of the message, else 0.
///
/// # Safety
/// `public` must hold 32 bytes, `signature` 64 and `message` `len`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn extras_ed25519_verify(
    public: *const u8,
    message: *const u8,
    len: usize,
    signature: *const u8,
) -> i32 {
    // SAFETY: the caller's promise above.
    unsafe { extras_ed25519::ed25519::verify(bytes(public, 32), bytes(message, len), bytes(signature, 64)).into() }
}

#[cfg(target_os = "none")]
mod board {
    use core::alloc::{GlobalAlloc, Layout};

    unsafe extern "C" {
        fn memalign(align: usize, size: usize) -> *mut u8;
        fn free(pointer: *mut u8);
    }

    /// The C library's heap, which the sketch already uses.
    struct Heap;

    // SAFETY: `memalign` returns a block of the asked size and alignment or null, and `free` takes it back.
    unsafe impl GlobalAlloc for Heap {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            // SAFETY: plain call into the C library.
            unsafe { memalign(layout.align().max(8), layout.size()) }
        }

        unsafe fn dealloc(&self, pointer: *mut u8, _: Layout) {
            // SAFETY: the pointer came from `memalign`.
            unsafe { free(pointer) }
        }
    }

    #[global_allocator]
    static HEAP: Heap = Heap;

    #[panic_handler]
    fn panic(_: &core::panic::PanicInfo) -> ! {
        loop {
            core::hint::spin_loop();
        }
    }
}
