//! Secure random bytes straight from the operating system: `getrandom` on Linux and Android, `getentropy` on
//! macOS, iOS and the BSDs, `BCryptGenRandom` (the system-preferred generator) on Windows, `random_get` under WASI.

use std::fmt;

/// The operating system could not give random bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error(pub i32);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the operating system random source failed (code {})", self.0)
    }
}

impl std::error::Error for Error {}

/// Fills `buffer` with secure random bytes.
pub fn fill(buffer: &mut [u8]) -> Result<(), Error> {
    imp::fill(buffer)
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod imp {
    use super::Error;

    unsafe extern "C" {
        fn getrandom(buf: *mut u8, len: usize, flags: u32) -> isize;
    }

    pub fn fill(mut buffer: &mut [u8]) -> Result<(), Error> {
        while !buffer.is_empty() {
            // SAFETY: the pointer and length describe the writable slice.
            let n = unsafe { getrandom(buffer.as_mut_ptr(), buffer.len(), 0) };
            if n < 0 {
                let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                if code == 4 {
                    // EINTR
                    continue;
                }
                return Err(Error(code));
            }
            buffer = &mut buffer[n as usize..];
        }
        Ok(())
    }
}

#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
mod imp {
    use super::Error;

    unsafe extern "C" {
        fn getentropy(buf: *mut u8, len: usize) -> i32;
    }

    pub fn fill(buffer: &mut [u8]) -> Result<(), Error> {
        // getentropy gives at most 256 bytes per call.
        for chunk in buffer.chunks_mut(256) {
            // SAFETY: the pointer and length describe the writable chunk.
            if unsafe { getentropy(chunk.as_mut_ptr(), chunk.len()) } != 0 {
                return Err(Error(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)));
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use super::Error;

    // The per-processor generator the system uses itself; `BCryptGenRandom` adds a layer on top of it.
    #[link(name = "bcryptprimitives", kind = "raw-dylib")]
    unsafe extern "system" {
        fn ProcessPrng(buf: *mut u8, len: usize) -> i32;
    }

    pub fn fill(buffer: &mut [u8]) -> Result<(), Error> {
        // SAFETY: the pointer and length describe the writable buffer. The function is documented to always succeed.
        match unsafe { ProcessPrng(buffer.as_mut_ptr(), buffer.len()) } {
            0 => Err(Error(0)),
            _ => Ok(()),
        }
    }
}

#[cfg(target_os = "wasi")]
mod imp {
    use super::Error;

    #[link(wasm_import_module = "wasi_snapshot_preview1")]
    unsafe extern "C" {
        fn random_get(buf: *mut u8, len: usize) -> u16;
    }

    pub fn fill(buffer: &mut [u8]) -> Result<(), Error> {
        // SAFETY: the pointer and length describe the writable slice.
        match unsafe { random_get(buffer.as_mut_ptr(), buffer.len()) } {
            0 => Ok(()),
            code => Err(Error(code.into())),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fills_and_differs() {
        let (mut a, mut b) = ([0u8; 600], [0u8; 600]);
        super::fill(&mut a).unwrap();
        super::fill(&mut b).unwrap();
        assert_ne!(a, b);
        assert!(a.iter().any(|&x| x != 0));
    }
}
