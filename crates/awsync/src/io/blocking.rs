//! Async I/O over a blocking std reader or writer: each operation runs on the blocking pool while the value and its
//! buffer travel with it. Files, the standard streams and (on Windows) pipes use this, as in tokio.

use super::{AsyncRead, AsyncSeek, AsyncWrite, ReadBuf};
use crate::task::JoinHandle;
use std::fmt;
use std::future::Future;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::pin::Pin;
use std::task::{Context, Poll, ready};

const MAX_BUF: usize = 2 * 1024 * 1024;

enum Op {
    Read(io::Result<usize>),
    Write(io::Result<()>),
    Flush(io::Result<()>),
    Seek(io::Result<u64>),
}

#[derive(Default)]
struct Buf {
    data: Vec<u8>,
    pos: usize,
}

impl Buf {
    fn unread(&self) -> usize {
        self.data.len() - self.pos
    }
}

enum State<T> {
    Idle(Option<(T, Buf)>),
    Busy(JoinHandle<(Op, T, Buf)>),
}

pub struct Blocking<T> {
    state: State<T>,
    error: Option<io::Error>,
    position: u64,
    /// The last background read returned no bytes: end of stream.
    eof: bool,
    /// The last background flush finished without error.
    flushed: bool,
    seek: Option<fn(&mut T, SeekFrom) -> io::Result<u64>>,
}

/// The value inside is never pinned; it moves to the pool and back by value.
impl<T> Unpin for Blocking<T> {}

impl<T> fmt::Debug for Blocking<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Blocking")
    }
}

impl<T: Send + 'static> Blocking<T> {
    pub(crate) fn new(inner: T) -> Self {
        Blocking {
            state: State::Idle(Some((inner, Buf::default()))),
            error: None,
            position: 0,
            eof: false,
            flushed: false,
            seek: None,
        }
    }

    pub(crate) fn seekable(inner: T) -> Self
    where
        T: Seek,
    {
        Blocking { seek: Some(|t, p| t.seek(p)), ..Blocking::new(inner) }
    }

    /// Waits for the running operation, if any, and returns the value and buffer.
    fn poll_idle(&mut self, cx: &mut Context<'_>) -> Poll<(T, Buf)> {
        loop {
            match &mut self.state {
                State::Idle(slot) => return Poll::Ready(slot.take().expect("blocking value present")),
                State::Busy(job) => {
                    let (op, inner, buf) = match ready!(Pin::new(job).poll(cx)) {
                        Ok(done) => done,
                        Err(e) => std::panic::resume_unwind(e.into_panic()),
                    };
                    match op {
                        Op::Write(Err(e)) | Op::Flush(Err(e)) => self.error = Some(e),
                        Op::Read(Err(e)) => self.error = Some(e),
                        Op::Read(Ok(0)) => self.eof = true,
                        Op::Flush(Ok(())) => self.flushed = true,
                        Op::Seek(r) => match r {
                            Ok(p) => self.position = p,
                            Err(e) => self.error = Some(e),
                        },
                        _ => {}
                    }
                    self.state = State::Idle(Some((inner, buf)));
                }
            }
        }
    }

    fn start(&mut self, inner: T, buf: Buf, job: impl FnOnce(&mut T, &mut Buf) -> Op + Send + 'static) {
        self.state = State::Busy(crate::task::spawn_blocking(move || {
            let (mut inner, mut buf) = (inner, buf);
            let op = job(&mut inner, &mut buf);
            (op, inner, buf)
        }));
    }

    fn put_back(&mut self, inner: T, buf: Buf) {
        self.state = State::Idle(Some((inner, buf)));
    }

    /// Gets the value back once no operation is running, for `File::into_std` and similar.
    pub(crate) async fn into_inner(mut self) -> T {
        let (inner, _) = std::future::poll_fn(|cx| self.poll_idle(cx)).await;
        inner
    }

    pub(crate) fn try_inner_mut(&mut self) -> Option<&mut T> {
        match &mut self.state {
            State::Idle(Some((t, _))) => Some(t),
            _ => None,
        }
    }
}

impl<T: Read + Send + 'static> AsyncRead for Blocking<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, dst: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        loop {
            let (inner, mut buf) = ready!(this.poll_idle(cx));
            if let Some(e) = this.error.take() {
                this.put_back(inner, buf);
                return Poll::Ready(Err(e));
            }
            if buf.unread() > 0 {
                let n = buf.unread().min(dst.remaining());
                dst.put_slice(&buf.data[buf.pos..buf.pos + n]);
                buf.pos += n;
                this.position += n as u64;
                this.put_back(inner, buf);
                return Poll::Ready(Ok(()));
            }
            if std::mem::take(&mut this.eof) {
                this.put_back(inner, buf);
                return Poll::Ready(Ok(()));
            }
            let want = dst.remaining().min(MAX_BUF);
            this.start(inner, buf, move |inner, buf| {
                buf.data.clear();
                buf.data.resize(want, 0);
                let r = inner.read(&mut buf.data);
                let n = *r.as_ref().unwrap_or(&0);
                buf.data.truncate(n);
                buf.pos = 0;
                Op::Read(r)
            });
        }
    }
}

impl<T: Write + Send + 'static> AsyncWrite for Blocking<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, src: &[u8]) -> Poll<io::Result<usize>> {
        let this = &mut *self;
        let (mut inner, mut buf) = ready!(this.poll_idle(cx));
        if let Some(e) = this.error.take() {
            this.put_back(inner, buf);
            return Poll::Ready(Err(e));
        }
        // Bytes read ahead but not handed out must be given back before writing, or the write lands too far on.
        let unread = buf.unread();
        if unread > 0
            && let Some(seek) = this.seek
            && let Err(e) = seek(&mut inner, SeekFrom::Current(-(unread as i64)))
        {
            this.put_back(inner, buf);
            return Poll::Ready(Err(e));
        }
        let n = src.len().min(MAX_BUF);
        buf.data.clear();
        buf.data.extend_from_slice(&src[..n]);
        buf.pos = 0;
        this.position += n as u64;
        this.start(inner, buf, |inner, buf| {
            let r = inner.write_all(&buf.data);
            buf.data.clear();
            Op::Write(r)
        });
        Poll::Ready(Ok(n))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = &mut *self;
        loop {
            let (inner, buf) = ready!(this.poll_idle(cx));
            if let Some(e) = this.error.take() {
                this.flushed = false;
                this.put_back(inner, buf);
                return Poll::Ready(Err(e));
            }
            if std::mem::take(&mut this.flushed) {
                this.put_back(inner, buf);
                return Poll::Ready(Ok(()));
            }
            this.start(inner, buf, |inner, _| Op::Flush(inner.flush()));
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.poll_flush(cx)
    }
}

impl<T: Send + 'static> AsyncSeek for Blocking<T> {
    fn start_seek(mut self: Pin<&mut Self>, position: SeekFrom) -> io::Result<()> {
        let this = &mut *self;
        let Some(seek) = this.seek else {
            return Err(io::Error::new(io::ErrorKind::Unsupported, "this stream cannot seek"));
        };
        let State::Idle(slot) = &mut this.state else {
            return Err(io::Error::other("other file operation is pending, call poll_complete before start_seek"));
        };
        let (inner, mut buf) = slot.take().expect("blocking value present");
        let position = match position {
            SeekFrom::Current(n) => SeekFrom::Current(n - buf.unread() as i64),
            other => other,
        };
        buf.data.clear();
        buf.pos = 0;
        this.start(inner, buf, move |inner, _| Op::Seek(seek(inner, position)));
        Ok(())
    }

    fn poll_complete(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<u64>> {
        let this = &mut *self;
        let (inner, buf) = ready!(this.poll_idle(cx));
        this.put_back(inner, buf);
        match this.error.take() {
            Some(e) => Poll::Ready(Err(e)),
            None => Poll::Ready(Ok(this.position)),
        }
    }
}
