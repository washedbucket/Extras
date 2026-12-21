//! The extension traits (`AsyncReadExt`, `AsyncWriteExt`, `AsyncBufReadExt`, `AsyncSeekExt`) and the named futures
//! they return. Named futures, not `async fn`, so their Send-ness follows the stream's in generic code too.

use super::{AsyncBufRead, AsyncRead, AsyncSeek, AsyncWrite, ReadBuf};
use std::future::Future;
use std::io::{self, SeekFrom};
use std::pin::Pin;
use std::task::{Context, Poll, ready};

fn eof() -> io::Error {
    io::Error::new(io::ErrorKind::UnexpectedEof, "early eof")
}

fn not_utf8() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "stream did not contain valid UTF-8")
}

macro_rules! read_num {
    ($($name:ident $le:ident: $t:ty;)*) => {$(
        fn $name(&mut self) -> impl Future<Output = io::Result<$t>> + '_
        where
            Self: Unpin,
        {
            async move {
                let mut b = [0u8; std::mem::size_of::<$t>()];
                ReadExact { r: self, buf: &mut b, pos: 0 }.await?;
                Ok(<$t>::from_be_bytes(b))
            }
        }
        fn $le(&mut self) -> impl Future<Output = io::Result<$t>> + '_
        where
            Self: Unpin,
        {
            async move {
                let mut b = [0u8; std::mem::size_of::<$t>()];
                ReadExact { r: self, buf: &mut b, pos: 0 }.await?;
                Ok(<$t>::from_le_bytes(b))
            }
        }
    )*};
}

macro_rules! write_num {
    ($($name:ident $le:ident: $t:ty;)*) => {$(
        fn $name(&mut self, n: $t) -> impl Future<Output = io::Result<()>> + '_
        where
            Self: Unpin,
        {
            async move { WriteAll { w: self, buf: &n.to_be_bytes() }.await }
        }
        fn $le(&mut self, n: $t) -> impl Future<Output = io::Result<()>> + '_
        where
            Self: Unpin,
        {
            async move { WriteAll { w: self, buf: &n.to_le_bytes() }.await }
        }
    )*};
}

pub trait AsyncReadExt: AsyncRead {
    fn read<'a>(&'a mut self, buf: &'a mut [u8]) -> Read<'a, Self>
    where
        Self: Unpin,
    {
        Read { r: self, buf }
    }

    fn read_exact<'a>(&'a mut self, buf: &'a mut [u8]) -> ReadExact<'a, Self>
    where
        Self: Unpin,
    {
        ReadExact { r: self, buf, pos: 0 }
    }

    fn read_to_end<'a>(&'a mut self, buf: &'a mut Vec<u8>) -> ReadToEnd<'a, Self>
    where
        Self: Unpin,
    {
        let start = buf.len();
        ReadToEnd { r: self, buf, start }
    }

    fn read_to_string<'a>(&'a mut self, buf: &'a mut String) -> ReadToString<'a, Self>
    where
        Self: Unpin,
    {
        ReadToString { r: self, out: buf, bytes: Vec::new() }
    }

    fn take(self, limit: u64) -> Take<Self>
    where
        Self: Sized,
    {
        Take { inner: self, limit }
    }

    fn read_u8(&mut self) -> impl Future<Output = io::Result<u8>> + '_
    where
        Self: Unpin,
    {
        async move {
            let mut b = [0u8; 1];
            ReadExact { r: self, buf: &mut b, pos: 0 }.await?;
            Ok(b[0])
        }
    }

    fn read_i8(&mut self) -> impl Future<Output = io::Result<i8>> + '_
    where
        Self: Unpin,
    {
        async move { Ok(self.read_u8().await? as i8) }
    }

    read_num! {
        read_u16 read_u16_le: u16;
        read_i16 read_i16_le: i16;
        read_u32 read_u32_le: u32;
        read_i32 read_i32_le: i32;
        read_u64 read_u64_le: u64;
        read_i64 read_i64_le: i64;
        read_u128 read_u128_le: u128;
        read_f32 read_f32_le: f32;
        read_f64 read_f64_le: f64;
    }
}

impl<R: AsyncRead + ?Sized> AsyncReadExt for R {}

pub trait AsyncWriteExt: AsyncWrite {
    fn write<'a>(&'a mut self, buf: &'a [u8]) -> Write<'a, Self>
    where
        Self: Unpin,
    {
        Write { w: self, buf }
    }

    fn write_all<'a>(&'a mut self, buf: &'a [u8]) -> WriteAll<'a, Self>
    where
        Self: Unpin,
    {
        WriteAll { w: self, buf }
    }

    fn write_vectored<'a, 'b>(&'a mut self, bufs: &'a [io::IoSlice<'b>]) -> WriteVectored<'a, 'b, Self>
    where
        Self: Unpin,
    {
        WriteVectored { w: self, bufs }
    }

    fn flush(&mut self) -> Flush<'_, Self>
    where
        Self: Unpin,
    {
        Flush { w: self }
    }

    fn shutdown(&mut self) -> Shutdown<'_, Self>
    where
        Self: Unpin,
    {
        Shutdown { w: self }
    }

    #[allow(clippy::redundant_async_block)]
    fn write_u8(&mut self, n: u8) -> impl Future<Output = io::Result<()>> + '_
    where
        Self: Unpin,
    {
        async move { WriteAll { w: self, buf: &[n] }.await }
    }

    write_num! {
        write_u16 write_u16_le: u16;
        write_i16 write_i16_le: i16;
        write_u32 write_u32_le: u32;
        write_i32 write_i32_le: i32;
        write_u64 write_u64_le: u64;
        write_i64 write_i64_le: i64;
        write_f32 write_f32_le: f32;
        write_f64 write_f64_le: f64;
    }
}

impl<W: AsyncWrite + ?Sized> AsyncWriteExt for W {}

pub trait AsyncBufReadExt: AsyncBufRead {
    fn fill_buf(&mut self) -> FillBuf<'_, Self>
    where
        Self: Unpin,
    {
        FillBuf { r: Some(self) }
    }

    fn consume(&mut self, amt: usize)
    where
        Self: Unpin,
    {
        Pin::new(self).consume(amt)
    }

    fn read_until<'a>(&'a mut self, delimiter: u8, buf: &'a mut Vec<u8>) -> ReadUntil<'a, Self>
    where
        Self: Unpin,
    {
        ReadUntil { r: self, delimiter, buf, read: 0 }
    }

    fn read_line<'a>(&'a mut self, buf: &'a mut String) -> ReadLine<'a, Self>
    where
        Self: Unpin,
    {
        ReadLine { r: self, out: buf, bytes: Vec::new() }
    }

    fn lines(self) -> super::Lines<Self>
    where
        Self: Sized,
    {
        super::Lines::new(self)
    }

    fn split(self, byte: u8) -> super::Split<Self>
    where
        Self: Sized,
    {
        super::Split::new(self, byte)
    }
}

impl<R: AsyncBufRead + ?Sized> AsyncBufReadExt for R {}

pub trait AsyncSeekExt: AsyncSeek {
    fn seek(&mut self, position: SeekFrom) -> Seek<'_, Self>
    where
        Self: Unpin,
    {
        Seek { s: self, position: Some(position) }
    }

    fn rewind(&mut self) -> Seek<'_, Self>
    where
        Self: Unpin,
    {
        self.seek(SeekFrom::Start(0))
    }

    fn stream_position(&mut self) -> Seek<'_, Self>
    where
        Self: Unpin,
    {
        self.seek(SeekFrom::Current(0))
    }
}

impl<S: AsyncSeek + ?Sized> AsyncSeekExt for S {}

pub struct Read<'a, R: ?Sized> {
    r: &'a mut R,
    buf: &'a mut [u8],
}

impl<R: AsyncRead + Unpin + ?Sized> Future for Read<'_, R> {
    type Output = io::Result<usize>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        let mut rb = ReadBuf::new(this.buf);
        ready!(Pin::new(&mut *this.r).poll_read(cx, &mut rb))?;
        Poll::Ready(Ok(rb.filled().len()))
    }
}

pub struct ReadExact<'a, R: ?Sized> {
    r: &'a mut R,
    buf: &'a mut [u8],
    pos: usize,
}

impl<R: AsyncRead + Unpin + ?Sized> Future for ReadExact<'_, R> {
    type Output = io::Result<usize>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        while this.pos < this.buf.len() {
            let mut rb = ReadBuf::new(&mut this.buf[this.pos..]);
            ready!(Pin::new(&mut *this.r).poll_read(cx, &mut rb))?;
            let n = rb.filled().len();
            if n == 0 {
                return Poll::Ready(Err(eof()));
            }
            this.pos += n;
        }
        Poll::Ready(Ok(this.pos))
    }
}

/// Reads into the spare capacity of `buf` until end of stream; shared by read_to_end and read_to_string.
fn poll_read_to_end<R: AsyncRead + Unpin + ?Sized>(
    r: &mut R,
    buf: &mut Vec<u8>,
    cx: &mut Context<'_>,
) -> Poll<io::Result<()>> {
    loop {
        if buf.capacity() - buf.len() < 32 {
            buf.reserve(buf.capacity().clamp(32, 1 << 20));
        }
        let mut rb = ReadBuf::uninit(buf.spare_capacity_mut());
        ready!(Pin::new(&mut *r).poll_read(cx, &mut rb))?;
        let n = rb.filled().len();
        if n == 0 {
            return Poll::Ready(Ok(()));
        }
        // The reader filled `n` bytes of the spare capacity.
        unsafe { buf.set_len(buf.len() + n) };
    }
}

pub struct ReadToEnd<'a, R: ?Sized> {
    r: &'a mut R,
    buf: &'a mut Vec<u8>,
    start: usize,
}

impl<R: AsyncRead + Unpin + ?Sized> Future for ReadToEnd<'_, R> {
    type Output = io::Result<usize>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        ready!(poll_read_to_end(this.r, this.buf, cx))?;
        Poll::Ready(Ok(this.buf.len() - this.start))
    }
}

pub struct ReadToString<'a, R: ?Sized> {
    r: &'a mut R,
    out: &'a mut String,
    bytes: Vec<u8>,
}

impl<R: AsyncRead + Unpin + ?Sized> Future for ReadToString<'_, R> {
    type Output = io::Result<usize>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        ready!(poll_read_to_end(this.r, &mut this.bytes, cx))?;
        let text = std::str::from_utf8(&this.bytes).map_err(|_| not_utf8())?;
        this.out.push_str(text);
        Poll::Ready(Ok(this.bytes.len()))
    }
}

pub struct Write<'a, W: ?Sized> {
    w: &'a mut W,
    buf: &'a [u8],
}

impl<W: AsyncWrite + Unpin + ?Sized> Future for Write<'_, W> {
    type Output = io::Result<usize>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        Pin::new(&mut *this.w).poll_write(cx, this.buf)
    }
}

pub struct WriteVectored<'a, 'b, W: ?Sized> {
    w: &'a mut W,
    bufs: &'a [io::IoSlice<'b>],
}

impl<W: AsyncWrite + Unpin + ?Sized> Future for WriteVectored<'_, '_, W> {
    type Output = io::Result<usize>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        Pin::new(&mut *this.w).poll_write_vectored(cx, this.bufs)
    }
}

pub struct WriteAll<'a, W: ?Sized> {
    w: &'a mut W,
    buf: &'a [u8],
}

impl<W: AsyncWrite + Unpin + ?Sized> Future for WriteAll<'_, W> {
    type Output = io::Result<()>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        while !this.buf.is_empty() {
            let n = ready!(Pin::new(&mut *this.w).poll_write(cx, this.buf))?;
            if n == 0 {
                return Poll::Ready(Err(io::ErrorKind::WriteZero.into()));
            }
            this.buf = &this.buf[n..];
        }
        Poll::Ready(Ok(()))
    }
}

pub struct Flush<'a, W: ?Sized> {
    w: &'a mut W,
}

impl<W: AsyncWrite + Unpin + ?Sized> Future for Flush<'_, W> {
    type Output = io::Result<()>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut *self.w).poll_flush(cx)
    }
}

pub struct Shutdown<'a, W: ?Sized> {
    w: &'a mut W,
}

impl<W: AsyncWrite + Unpin + ?Sized> Future for Shutdown<'_, W> {
    type Output = io::Result<()>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut *self.w).poll_shutdown(cx)
    }
}

pub struct FillBuf<'a, R: ?Sized> {
    r: Option<&'a mut R>,
}

impl<'a, R: AsyncBufRead + Unpin + ?Sized> Future for FillBuf<'a, R> {
    type Output = io::Result<&'a [u8]>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let r = self.r.take().expect("FillBuf polled after completion");
        let raw: *mut R = r;
        // The slice must live for 'a, which only the consumed &'a mut can give; on Pending the same reference is put
        // back untouched, so no two live borrows ever exist.
        match Pin::new(unsafe { &mut *raw }).poll_fill_buf(cx) {
            Poll::Ready(out) => Poll::Ready(out),
            Poll::Pending => {
                self.r = Some(unsafe { &mut *raw });
                Poll::Pending
            }
        }
    }
}

/// Appends bytes up to and including `delimiter`; shared by read_until, read_line, lines and split.
pub(crate) fn poll_read_until<R: AsyncBufRead + ?Sized>(
    mut r: Pin<&mut R>,
    cx: &mut Context<'_>,
    delimiter: u8,
    buf: &mut Vec<u8>,
    read: &mut usize,
) -> Poll<io::Result<usize>> {
    loop {
        let (done, used) = {
            let available = ready!(r.as_mut().poll_fill_buf(cx))?;
            match available.iter().position(|b| *b == delimiter) {
                Some(i) => {
                    buf.extend_from_slice(&available[..=i]);
                    (true, i + 1)
                }
                None => {
                    buf.extend_from_slice(available);
                    (available.is_empty(), available.len())
                }
            }
        };
        r.as_mut().consume(used);
        *read += used;
        if done {
            return Poll::Ready(Ok(std::mem::take(read)));
        }
    }
}

pub struct ReadUntil<'a, R: ?Sized> {
    r: &'a mut R,
    delimiter: u8,
    buf: &'a mut Vec<u8>,
    read: usize,
}

impl<R: AsyncBufRead + Unpin + ?Sized> Future for ReadUntil<'_, R> {
    type Output = io::Result<usize>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        poll_read_until(Pin::new(&mut *this.r), cx, this.delimiter, this.buf, &mut this.read)
    }
}

pub struct ReadLine<'a, R: ?Sized> {
    r: &'a mut R,
    out: &'a mut String,
    bytes: Vec<u8>,
}

impl<R: AsyncBufRead + Unpin + ?Sized> Future for ReadLine<'_, R> {
    type Output = io::Result<usize>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        let mut read = 0;
        ready!(poll_read_until(Pin::new(&mut *this.r), cx, b'\n', &mut this.bytes, &mut read))?;
        let bytes = std::mem::take(&mut this.bytes);
        let text = String::from_utf8(bytes).map_err(|_| not_utf8())?;
        this.out.push_str(&text);
        Poll::Ready(Ok(text.len()))
    }
}

pub struct Seek<'a, S: ?Sized> {
    s: &'a mut S,
    position: Option<SeekFrom>,
}

impl<S: AsyncSeek + Unpin + ?Sized> Future for Seek<'_, S> {
    type Output = io::Result<u64>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = &mut *self;
        if let Some(position) = this.position {
            // Finish any earlier seek before starting this one, as tokio does.
            ready!(Pin::new(&mut *this.s).poll_complete(cx))?;
            Pin::new(&mut *this.s).start_seek(position)?;
            this.position = None;
        }
        Pin::new(&mut *this.s).poll_complete(cx)
    }
}

/// A reader that stops after `limit` bytes.
#[derive(Debug)]
pub struct Take<R> {
    inner: R,
    limit: u64,
}

impl<R> Take<R> {
    pub fn limit(&self) -> u64 {
        self.limit
    }

    pub fn set_limit(&mut self, limit: u64) {
        self.limit = limit;
    }

    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    pub fn get_mut(&mut self) -> &mut R {
        &mut self.inner
    }

    pub fn into_inner(self) -> R {
        self.inner
    }
}

impl<R: AsyncRead + Unpin> AsyncRead for Take<R> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        if self.limit == 0 {
            return Poll::Ready(Ok(()));
        }
        let max = self.limit.min(buf.remaining() as u64) as usize;
        let mut sub = buf.take(max);
        ready!(Pin::new(&mut self.inner).poll_read(cx, &mut sub))?;
        let n = sub.filled().len();
        // `sub` wrote into buf's unfilled part, so those bytes are initialised.
        unsafe { buf.assume_init(n) };
        buf.advance(n);
        self.limit -= n as u64;
        Poll::Ready(Ok(()))
    }
}

impl<R: AsyncBufRead + Unpin> AsyncBufRead for Take<R> {
    fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        let this = self.get_mut();
        if this.limit == 0 {
            return Poll::Ready(Ok(&[]));
        }
        let limit = this.limit;
        let available = ready!(Pin::new(&mut this.inner).poll_fill_buf(cx))?;
        let n = (limit.min(available.len() as u64)) as usize;
        Poll::Ready(Ok(&available[..n]))
    }

    fn consume(mut self: Pin<&mut Self>, amt: usize) {
        let amt = (amt as u64).min(self.limit) as usize;
        self.limit -= amt as u64;
        Pin::new(&mut self.inner).consume(amt);
    }
}
