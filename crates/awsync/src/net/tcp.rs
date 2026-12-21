//! TCP: listeners, streams (with borrowed and owned halves) and TcpSocket for setting options before connecting.
//! Borrowed halves (`TcpStream::split`) and owned halves (`TcpStream::into_split`).

use super::addr::{ToSocketAddrs, each_addr};
use crate::driver::{Direction, PollEvented};
use crate::io::{AsyncRead, AsyncWrite, ReadBuf};
use crate::sys;
use std::fmt;
use std::io;
use std::net::{Shutdown, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

pub use split::{OwnedReadHalf, OwnedWriteHalf, ReadHalf, ReuniteError, WriteHalf};

pub struct TcpListener {
    io: PollEvented<std::net::TcpListener>,
}

impl TcpListener {
    pub async fn bind<A: ToSocketAddrs>(addr: A) -> io::Result<TcpListener> {
        each_addr(addr, |a| async move { TcpListener::from_std(std::net::TcpListener::bind(a)?) }).await
    }

    pub fn from_std(listener: std::net::TcpListener) -> io::Result<TcpListener> {
        listener.set_nonblocking(true)?;
        Ok(TcpListener { io: PollEvented::new(listener)? })
    }

    pub fn into_std(self) -> io::Result<std::net::TcpListener> {
        let l = self.io.into_inner();
        l.set_nonblocking(false)?;
        Ok(l)
    }

    pub async fn accept(&self) -> io::Result<(TcpStream, SocketAddr)> {
        let (s, peer) = self.io.io(Direction::Read, |l| l.accept()).await?;
        Ok((TcpStream::from_std(s)?, peer))
    }

    pub fn poll_accept(&self, cx: &mut Context<'_>) -> Poll<io::Result<(TcpStream, SocketAddr)>> {
        match self.io.poll_io(Direction::Read, cx, |l| l.accept()) {
            Poll::Ready(Ok((s, peer))) => Poll::Ready(TcpStream::from_std(s).map(|s| (s, peer))),
            Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
            Poll::Pending => Poll::Pending,
        }
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.io.get_ref().local_addr()
    }

    pub fn ttl(&self) -> io::Result<u32> {
        self.io.get_ref().ttl()
    }

    pub fn set_ttl(&self, ttl: u32) -> io::Result<()> {
        self.io.get_ref().set_ttl(ttl)
    }
}

impl fmt::Debug for TcpListener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.io.get_ref().fmt(f)
    }
}

pub struct TcpStream {
    pub(crate) io: PollEvented<std::net::TcpStream>,
}

impl TcpStream {
    pub async fn connect<A: ToSocketAddrs>(addr: A) -> io::Result<TcpStream> {
        each_addr(addr, |a| async move {
            let socket = if a.is_ipv6() { TcpSocket::new_v6()? } else { TcpSocket::new_v4()? };
            socket.connect(a).await
        })
        .await
    }

    pub fn from_std(stream: std::net::TcpStream) -> io::Result<TcpStream> {
        stream.set_nonblocking(true)?;
        Ok(TcpStream { io: PollEvented::new(stream)? })
    }

    pub fn into_std(self) -> io::Result<std::net::TcpStream> {
        let s = self.io.into_inner();
        s.set_nonblocking(false)?;
        Ok(s)
    }

    /// Waits for a connect started without blocking to finish.
    async fn finish_connect(self) -> io::Result<TcpStream> {
        let pending = |e: &io::Error| {
            e.kind() == io::ErrorKind::NotConnected || (cfg!(windows) && e.raw_os_error() == Some(10057))
        };
        if cfg!(windows) {
            // Windows answers peer_addr while the connect is still under way, so the write event comes first there.
            let mut seen = None;
            std::future::poll_fn(|cx| self.io.sched.poll_ready(Direction::Write, cx, &mut seen)).await;
            if let Some(e) = self.io.get_ref().take_error()? {
                return Err(e);
            }
        }
        loop {
            // Looked at before the state is read, so a connect that finishes in between still wakes the wait.
            let mut seen = self.io.sched.mark(Direction::Write);
            match self.io.get_ref().peer_addr() {
                Ok(_) => return Ok(self),
                Err(e) if pending(&e) => {
                    if let Some(e) = self.io.get_ref().take_error()?.filter(|e| !pending(e)) {
                        return Err(e);
                    }
                    std::future::poll_fn(|cx| self.io.sched.poll_ready(Direction::Write, cx, &mut seen)).await;
                }
                Err(e) => return Err(e),
            }
        }
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.io.get_ref().local_addr()
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.io.get_ref().peer_addr()
    }

    pub fn take_error(&self) -> io::Result<Option<io::Error>> {
        self.io.get_ref().take_error()
    }

    pub fn nodelay(&self) -> io::Result<bool> {
        self.io.get_ref().nodelay()
    }

    pub fn set_nodelay(&self, on: bool) -> io::Result<()> {
        self.io.get_ref().set_nodelay(on)
    }

    pub fn ttl(&self) -> io::Result<u32> {
        self.io.get_ref().ttl()
    }

    pub fn set_ttl(&self, ttl: u32) -> io::Result<()> {
        self.io.get_ref().set_ttl(ttl)
    }

    pub async fn peek(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.io.io(Direction::Read, |s| s.peek(buf)).await
    }

    pub fn poll_peek(&self, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<usize>> {
        let dst = buf.initialize_unfilled();
        match self.io.poll_io(Direction::Read, cx, |s| s.peek(dst)) {
            Poll::Ready(Ok(n)) => {
                buf.advance(n);
                Poll::Ready(Ok(n))
            }
            other => other,
        }
    }

    pub async fn readable(&self) -> io::Result<()> {
        let mut seen = None;
        std::future::poll_fn(|cx| self.io.sched.poll_ready(Direction::Read, cx, &mut seen)).await;
        Ok(())
    }

    pub async fn writable(&self) -> io::Result<()> {
        let mut seen = None;
        std::future::poll_fn(|cx| self.io.sched.poll_ready(Direction::Write, cx, &mut seen)).await;
        Ok(())
    }

    pub fn try_read(&self, buf: &mut [u8]) -> io::Result<usize> {
        use std::io::Read;
        self.io.get_ref().read(buf)
    }

    pub fn try_write(&self, buf: &[u8]) -> io::Result<usize> {
        use std::io::Write;
        self.io.get_ref().write(buf)
    }

    pub fn split(&mut self) -> (ReadHalf<'_>, WriteHalf<'_>) {
        split::split(self)
    }

    pub fn into_split(self) -> (OwnedReadHalf, OwnedWriteHalf) {
        split::into_split(self)
    }

    pub(crate) fn shutdown_std(&self, how: Shutdown) -> io::Result<()> {
        match self.io.get_ref().shutdown(how) {
            Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
            other => other,
        }
    }
}

impl AsyncRead for TcpStream {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.io.poll_read(cx, buf)
    }
}

impl AsyncWrite for TcpStream {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.io.poll_write(cx, buf)
    }
    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        self.io.poll_write_vectored(cx, bufs)
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(self.shutdown_std(Shutdown::Write))
    }
}

impl fmt::Debug for TcpStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.io.get_ref().fmt(f)
    }
}

#[cfg(unix)]
impl std::os::fd::AsRawFd for TcpStream {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        self.io.get_ref().as_raw_fd()
    }
}

#[cfg(windows)]
impl std::os::windows::io::AsRawSocket for TcpStream {
    fn as_raw_socket(&self) -> std::os::windows::io::RawSocket {
        self.io.get_ref().as_raw_socket()
    }
}

/// A TCP socket that has not connected or listened yet.
pub struct TcpSocket {
    inner: std::net::TcpStream,
}

impl TcpSocket {
    pub fn new_v4() -> io::Result<TcpSocket> {
        Ok(TcpSocket { inner: sys::net::tcp_socket(false)? })
    }

    pub fn new_v6() -> io::Result<TcpSocket> {
        Ok(TcpSocket { inner: sys::net::tcp_socket(true)? })
    }

    pub fn set_reuseaddr(&self, on: bool) -> io::Result<()> {
        sys::net::reuse_raw(&self.inner, on)
    }

    pub fn set_nodelay(&self, on: bool) -> io::Result<()> {
        self.inner.set_nodelay(on)
    }

    pub fn bind(&self, addr: SocketAddr) -> io::Result<()> {
        sys::net::bind_raw(&self.inner, &addr)
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    pub async fn connect(self, addr: SocketAddr) -> io::Result<TcpStream> {
        self.inner.set_nonblocking(true)?;
        let done = sys::net::start_connect(&self.inner, &addr)?;
        let stream = TcpStream::from_std(self.inner)?;
        if done { Ok(stream) } else { stream.finish_connect().await }
    }

    pub fn listen(self, backlog: u32) -> io::Result<TcpListener> {
        sys::net::listen_raw(&self.inner, backlog)?;
        TcpListener::from_std(sys::net::into_listener(self.inner))
    }

    /// Current limit: stored nowhere; the OS default linger applies. Add SO_LINGER through FFI when a caller needs it.
    pub fn set_linger(&self, _dur: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
}

impl fmt::Debug for TcpSocket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TcpSocket")
    }
}

mod split {
    use super::*;

    pub struct ReadHalf<'a>(&'a TcpStream);
    pub struct WriteHalf<'a>(&'a TcpStream);

    pub(super) fn split(stream: &mut TcpStream) -> (ReadHalf<'_>, WriteHalf<'_>) {
        (ReadHalf(stream), WriteHalf(stream))
    }

    impl ReadHalf<'_> {
        pub async fn peek(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0.peek(buf).await
        }
    }

    impl AsyncRead for ReadHalf<'_> {
        fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            self.0.io.poll_read(cx, buf)
        }
    }

    impl AsyncWrite for WriteHalf<'_> {
        fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
            self.0.io.poll_write(cx, buf)
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(self.0.shutdown_std(Shutdown::Write))
        }
    }

    #[derive(Debug)]
    pub struct OwnedReadHalf {
        inner: Arc<TcpStream>,
    }

    /// Dropping the write half shuts down the write direction, as in tokio.
    #[derive(Debug)]
    pub struct OwnedWriteHalf {
        inner: Arc<TcpStream>,
        shutdown_on_drop: bool,
    }

    /// The halves came from different streams.
    #[derive(Debug)]
    pub struct ReuniteError(pub OwnedReadHalf, pub OwnedWriteHalf);

    impl fmt::Display for ReuniteError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("tried to reunite halves that are not from the same socket")
        }
    }

    impl std::error::Error for ReuniteError {}

    pub(super) fn into_split(stream: TcpStream) -> (OwnedReadHalf, OwnedWriteHalf) {
        let inner = Arc::new(stream);
        (OwnedReadHalf { inner: inner.clone() }, OwnedWriteHalf { inner, shutdown_on_drop: true })
    }

    impl OwnedReadHalf {
        pub fn reunite(self, other: OwnedWriteHalf) -> Result<TcpStream, ReuniteError> {
            if !Arc::ptr_eq(&self.inner, &other.inner) {
                return Err(ReuniteError(self, other));
            }
            let mut other = other;
            other.shutdown_on_drop = false;
            drop(other);
            Ok(Arc::try_unwrap(self.inner).expect("both halves were given back"))
        }

        pub fn peer_addr(&self) -> io::Result<SocketAddr> {
            self.inner.peer_addr()
        }

        pub fn local_addr(&self) -> io::Result<SocketAddr> {
            self.inner.local_addr()
        }

        pub async fn peek(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.inner.peek(buf).await
        }
    }

    impl OwnedWriteHalf {
        pub fn reunite(self, other: OwnedReadHalf) -> Result<TcpStream, ReuniteError> {
            other.reunite(self)
        }

        pub fn forget(mut self) {
            self.shutdown_on_drop = false;
        }

        pub fn peer_addr(&self) -> io::Result<SocketAddr> {
            self.inner.peer_addr()
        }

        pub fn local_addr(&self) -> io::Result<SocketAddr> {
            self.inner.local_addr()
        }
    }

    impl Drop for OwnedWriteHalf {
        fn drop(&mut self) {
            if self.shutdown_on_drop {
                let _ = self.inner.shutdown_std(Shutdown::Write);
            }
        }
    }

    impl AsyncRead for OwnedReadHalf {
        fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
            self.inner.io.poll_read(cx, buf)
        }
    }

    impl AsyncWrite for OwnedWriteHalf {
        fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
            self.inner.io.poll_write(cx, buf)
        }
        fn poll_write_vectored(
            self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            bufs: &[io::IoSlice<'_>],
        ) -> Poll<io::Result<usize>> {
            self.inner.io.poll_write_vectored(cx, bufs)
        }
        fn is_write_vectored(&self) -> bool {
            true
        }
        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            let r = self.inner.shutdown_std(Shutdown::Write);
            if r.is_ok() {
                self.shutdown_on_drop = false;
            }
            Poll::Ready(r)
        }
    }
}
