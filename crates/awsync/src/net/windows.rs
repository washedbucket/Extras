//! Windows named pipes (client side).
//! Opening a named pipe as a client.
//!
//! Current limit: the pipe is driven through the blocking pool one operation at a time, so a pending read holds back
//! a write. That suits request-and-answer protocols such as the SSH agent; use overlapped I/O for full duplex.

pub mod named_pipe {
    use crate::io::{AsyncRead, AsyncWrite, Blocking, ReadBuf};
    use std::ffi::OsStr;
    use std::fs::File;
    use std::io;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    #[derive(Debug, Clone, Default)]
    pub struct ClientOptions {
        read: bool,
        write: bool,
    }

    impl ClientOptions {
        pub fn new() -> Self {
            ClientOptions { read: true, write: true }
        }

        pub fn read(&mut self, on: bool) -> &mut Self {
            self.read = on;
            self
        }

        pub fn write(&mut self, on: bool) -> &mut Self {
            self.write = on;
            self
        }

        pub fn open(&self, addr: impl AsRef<OsStr>) -> io::Result<NamedPipeClient> {
            let file = std::fs::OpenOptions::new().read(self.read).write(self.write).open(addr.as_ref())?;
            Ok(NamedPipeClient { inner: Blocking::new(file) })
        }
    }

    #[derive(Debug)]
    pub struct NamedPipeClient {
        inner: Blocking<File>,
    }

    impl AsyncRead for NamedPipeClient {
        fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            Pin::new(&mut self.inner).poll_read(cx, buf)
        }
    }

    impl AsyncWrite for NamedPipeClient {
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
}
