//! DEFLATE (RFC 1951) with its zlib (RFC 1950) and gzip (RFC 1952) wrappers. Decoding is incremental: input can
//! arrive in pieces and output comes out as it is made, so a reader capped with `take` stops a decompression bomb
//! early. Encoding uses LZ77 with hash chains and picks stored, fixed or dynamic Huffman blocks, whichever is
//! smallest. The `read`/`write` types have the shape of the `flate2` crate's.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io::{self, Read, Write};

/// ---------------------------------------------------------------------------------------------------------------
/// Checksums
/// Eight tables, so eight bytes go in at once: table `k` carries a byte past `k` more bytes of zeros.
const fn crc_tables() -> [[u32; 256]; 8] {
    let mut tables = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        tables[0][i] = c;
        i += 1;
    }
    let mut k = 1;
    while k < 8 {
        let mut i = 0;
        while i < 256 {
            let c = tables[k - 1][i];
            tables[k][i] = tables[0][(c & 0xff) as usize] ^ (c >> 8);
            i += 1;
        }
        k += 1;
    }
    tables
}

static CRC_TABLES: [[u32; 256]; 8] = crc_tables();

/// CRC-32 (the gzip and ZIP checksum), fed in pieces.
#[derive(Clone, Default)]
pub struct Crc {
    crc: u32,
    amount: u32,
}

impl Crc {
    pub fn new() -> Crc {
        Crc::default()
    }

    pub fn update(&mut self, data: &[u8]) {
        let mut c = !self.crc;
        let (eights, rest) = data.as_chunks::<8>();
        for chunk in eights {
            let v = u64::from_le_bytes(*chunk) ^ c as u64;
            c = CRC_TABLES.iter().rev().enumerate().fold(0, |x, (i, table)| x ^ table[(v >> (8 * i)) as u8 as usize]);
        }
        for &b in rest {
            c = CRC_TABLES[0][((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
        }
        self.crc = !c;
        self.amount = self.amount.wrapping_add(data.len() as u32);
    }

    pub fn sum(&self) -> u32 {
        self.crc
    }

    pub fn amount(&self) -> u32 {
        self.amount
    }
}

pub fn crc32(data: &[u8]) -> u32 {
    let mut c = Crc::new();
    c.update(data);
    c.sum()
}

fn adler32(mut a: u32, data: &[u8]) -> u32 {
    let (mut s1, mut s2) = (a & 0xffff, a >> 16);
    for chunk in data.chunks(5552) {
        for &b in chunk {
            s1 += b as u32;
            s2 += s1;
        }
        s1 %= 65521;
        s2 %= 65521;
    }
    a = (s2 << 16) | s1;
    a
}

/// ---------------------------------------------------------------------------------------------------------------
/// Tables shared by both directions
const LEN_BASE: [u16; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145,
    8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
/// The order code-length code lengths are sent in.
const CL_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

fn fixed_lengths() -> ([u8; 288], [u8; 30]) {
    let mut lit = [0u8; 288];
    lit[..144].fill(8);
    lit[144..256].fill(9);
    lit[256..280].fill(7);
    lit[280..].fill(8);
    (lit, [5u8; 30])
}

/// ---------------------------------------------------------------------------------------------------------------
/// Inflate
fn corrupt(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("compressed data is damaged: {what}"))
}

/// Not enough input yet; the decoder rolls back to the last whole step and waits for more.
struct Short;

const FAST: u32 = 9;

struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
    /// Indexed by the next FAST bits: (symbol, length), length 0 when the code is longer.
    fast: Vec<(u16, u8)>,
}

impl Huffman {
    fn new(lengths: &[u8]) -> io::Result<Huffman> {
        let mut counts = [0u16; 16];
        for &l in lengths {
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        let mut left: i32 = 1;
        for &c in &counts[1..] {
            left = left * 2 - c as i32;
            if left < 0 {
                return Err(corrupt("a Huffman code is over-subscribed"));
            }
        }
        let mut offsets = [0u16; 16];
        for len in 1..15 {
            offsets[len + 1] = offsets[len] + counts[len];
        }
        let mut symbols = vec![0u16; lengths.len()];
        for (sym, &l) in lengths.iter().enumerate() {
            if l != 0 {
                symbols[offsets[l as usize] as usize] = sym as u16;
                offsets[l as usize] += 1;
            }
        }
        let mut fast = vec![(0u16, 0u8); 1 << FAST];
        let mut code = 0u32;
        let mut next = [0u32; 16];
        for len in 1..16 {
            code = (code + counts[len - 1] as u32) << 1;
            next[len] = code;
        }
        for (sym, &l) in lengths.iter().enumerate() {
            let l = l as u32;
            if l == 0 || l > FAST {
                continue;
            }
            let c = next[l as usize];
            next[l as usize] += 1;
            let reversed = c.reverse_bits() >> (32 - l);
            let mut i = reversed;
            while i < 1 << FAST {
                fast[i as usize] = (sym as u16, l as u8);
                i += 1 << l;
            }
        }
        Ok(Huffman { counts, symbols, fast })
    }
}

enum Block {
    Header,
    Stored(usize),
    Codes(Box<(Huffman, Huffman)>),
    Done,
}

/// A raw DEFLATE decoder fed with `push` and run with `step`.
struct Inflater {
    input: Vec<u8>,
    bit: usize,
    out: Vec<u8>,
    /// Where the output not yet handed out starts; what is before it is kept as the 32 KB window.
    taken: usize,
    block: Block,
    last: bool,
}

const WINDOW: usize = 32 * 1024;

impl Inflater {
    fn new() -> Inflater {
        Inflater { input: Vec::new(), bit: 0, out: Vec::new(), taken: 0, block: Block::Header, last: false }
    }

    fn push(&mut self, data: &[u8]) {
        let used = self.bit / 8;
        if used > 64 * 1024 {
            self.input.drain(..used);
            self.bit -= used * 8;
        }
        self.input.extend_from_slice(data);
    }

    fn done(&self) -> bool {
        matches!(self.block, Block::Done)
    }

    /// Bytes of input after the end of the stream (or after what has been read so far).
    fn rest(&self) -> &[u8] {
        &self.input[self.bit.div_ceil(8).min(self.input.len())..]
    }

    fn pending(&self) -> &[u8] {
        &self.out[self.taken..]
    }

    fn take_out(&mut self, n: usize) {
        self.taken += n;
        if self.taken > 4 * WINDOW {
            let drop = self.taken - WINDOW;
            self.out.drain(..drop);
            self.taken -= drop;
        }
    }

    fn bits(&mut self, n: u32) -> Result<u32, Short> {
        if n == 0 {
            return Ok(0);
        }
        if self.bit + n as usize > self.input.len() * 8 {
            return Err(Short);
        }
        let mut v = 0u32;
        for i in 0..n {
            let at = self.bit + i as usize;
            v |= ((self.input[at / 8] >> (at % 8)) as u32 & 1) << i;
        }
        self.bit += n as usize;
        Ok(v)
    }

    fn peek(&self, n: u32) -> Option<u32> {
        if self.bit + n as usize > self.input.len() * 8 {
            return None;
        }
        let byte = self.bit / 8;
        let mut word = 0u64;
        for (i, b) in self.input[byte..(byte + 8).min(self.input.len())].iter().enumerate() {
            word |= (*b as u64) << (8 * i);
        }
        Some(((word >> (self.bit % 8)) & ((1 << n) - 1)) as u32)
    }

    fn decode(&mut self, h: &Huffman) -> io::Result<Result<u16, Short>> {
        if let Some(bits) = self.peek(FAST) {
            let (sym, len) = h.fast[bits as usize];
            if len != 0 {
                self.bit += len as usize;
                return Ok(Ok(sym));
            }
        }
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            match self.bits(1) {
                Ok(b) => code |= b as i32,
                Err(s) => return Ok(Err(s)),
            }
            let count = h.counts[len] as i32;
            if code - count < first {
                return Ok(Ok(h.symbols[(index + code - first) as usize]));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(corrupt("an unknown Huffman code"))
    }

    /// Decodes until `want` bytes are waiting, the input runs out, or the stream ends.
    fn step(&mut self, want: usize) -> io::Result<()> {
        while self.out.len() - self.taken < want {
            let mark = self.bit;
            match self.unit()? {
                Ok(true) => {}
                Ok(false) => return Ok(()),
                Err(Short) => {
                    self.bit = mark;
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// One whole step: a block header, a stored chunk or one symbol. Ok(false) when the stream has ended.
    fn unit(&mut self) -> io::Result<Result<bool, Short>> {
        macro_rules! need {
            ($e:expr) => {
                match $e {
                    Ok(v) => v,
                    Err(Short) => return Ok(Err(Short)),
                }
            };
        }
        match &mut self.block {
            Block::Done => Ok(Ok(false)),
            Block::Header => {
                if self.last {
                    self.block = Block::Done;
                    return Ok(Ok(false));
                }
                let last = need!(self.bits(1)) == 1;
                match need!(self.bits(2)) {
                    0 => {
                        self.bit = self.bit.div_ceil(8) * 8;
                        let len = need!(self.bits(16));
                        let nlen = need!(self.bits(16));
                        if len != !nlen & 0xffff {
                            return Err(corrupt("a stored block's length check fails"));
                        }
                        self.block = Block::Stored(len as usize);
                    }
                    1 => {
                        let (lit, dist) = fixed_lengths();
                        self.block = Block::Codes(Box::new((Huffman::new(&lit)?, Huffman::new(&dist)?)));
                    }
                    2 => {
                        let hlit = need!(self.bits(5)) as usize + 257;
                        let hdist = need!(self.bits(5)) as usize + 1;
                        let hclen = need!(self.bits(4)) as usize + 4;
                        if hlit > 286 || hdist > 30 {
                            return Err(corrupt("too many codes"));
                        }
                        let mut cl = [0u8; 19];
                        for &i in &CL_ORDER[..hclen] {
                            cl[i] = need!(self.bits(3)) as u8;
                        }
                        let cl = Huffman::new(&cl)?;
                        let mut lengths = vec![0u8; hlit + hdist];
                        let mut i = 0;
                        while i < lengths.len() {
                            let sym = need!(self.decode(&cl)?);
                            let (value, repeat) = match sym {
                                0..=15 => (sym as u8, 1),
                                16 => {
                                    let prev = *lengths[..i]
                                        .last()
                                        .ok_or_else(|| corrupt("a repeat with nothing before it"))?;
                                    (prev, 3 + need!(self.bits(2)) as usize)
                                }
                                17 => (0, 3 + need!(self.bits(3)) as usize),
                                _ => (0, 11 + need!(self.bits(7)) as usize),
                            };
                            if i + repeat > lengths.len() {
                                return Err(corrupt("code lengths run past the end"));
                            }
                            lengths[i..i + repeat].fill(value);
                            i += repeat;
                        }
                        if lengths[256] == 0 {
                            return Err(corrupt("no end-of-block code"));
                        }
                        self.block =
                            Block::Codes(Box::new((Huffman::new(&lengths[..hlit])?, Huffman::new(&lengths[hlit..])?)));
                    }
                    _ => return Err(corrupt("an unknown block type")),
                }
                self.last = last;
                Ok(Ok(true))
            }
            Block::Stored(left) => {
                let left = *left;
                let at = self.bit / 8;
                let n = left.min(self.input.len() - at).min(64 * 1024);
                if n == 0 && left > 0 {
                    return Ok(Err(Short));
                }
                self.out.extend_from_slice(&self.input[at..at + n]);
                self.bit += n * 8;
                self.block = if left == n { Block::Header } else { Block::Stored(left - n) };
                Ok(Ok(true))
            }
            Block::Codes(_) => {
                let Block::Codes(tables) = std::mem::replace(&mut self.block, Block::Done) else { unreachable!() };
                let result = self.symbol(&tables);
                if !matches!(result, Ok(Ok(false))) {
                    self.block = Block::Codes(tables);
                } else {
                    self.block = Block::Header;
                }
                result.map(|r| r.map(|_| true))
            }
        }
    }

    /// One literal or match; Ok(false) at the end of the block.
    fn symbol(&mut self, tables: &(Huffman, Huffman)) -> io::Result<Result<bool, Short>> {
        let sym = match self.decode(&tables.0)? {
            Ok(s) => s as usize,
            Err(s) => return Ok(Err(s)),
        };
        if sym < 256 {
            self.out.push(sym as u8);
            return Ok(Ok(true));
        }
        if sym == 256 {
            return Ok(Ok(false));
        }
        let i = sym - 257;
        if i >= 29 {
            return Err(corrupt("an unknown length code"));
        }
        let len = match self.bits(LEN_EXTRA[i] as u32) {
            Ok(e) => LEN_BASE[i] as usize + e as usize,
            Err(s) => return Ok(Err(s)),
        };
        let d = match self.decode(&tables.1)? {
            Ok(d) => d as usize,
            Err(s) => return Ok(Err(s)),
        };
        if d >= 30 {
            return Err(corrupt("an unknown distance code"));
        }
        let dist = match self.bits(DIST_EXTRA[d] as u32) {
            Ok(e) => DIST_BASE[d] as usize + e as usize,
            Err(s) => return Ok(Err(s)),
        };
        if dist > self.out.len() {
            return Err(corrupt("a distance reaches before the start"));
        }
        let from = self.out.len() - dist;
        if dist >= len {
            self.out.extend_from_within(from..from + len);
        } else {
            for k in 0..len {
                let b = self.out[from + k];
                self.out.push(b);
            }
        }
        Ok(Ok(true))
    }
}

/// ---------------------------------------------------------------------------------------------------------------
/// Wrapped streams
#[derive(Clone, Copy, PartialEq)]
enum Format {
    Raw,
    Zlib,
    Gzip { multi: bool },
}

#[derive(PartialEq)]
enum Stage {
    Header,
    Body,
    Trailer,
    End,
}

/// A decoder for one format, fed in pieces.
struct Decoder {
    format: Format,
    stage: Stage,
    inflate: Inflater,
    crc: Crc,
    adler: u32,
    /// Bytes waiting before the body starts or after it ends (headers and trailers).
    edge: Vec<u8>,
    /// How much input the finished stream used, counted from the start.
    used: u64,
    pushed: u64,
}

impl Decoder {
    fn new(format: Format) -> Decoder {
        let stage = if format == Format::Raw { Stage::Body } else { Stage::Header };
        Decoder {
            format,
            stage,
            inflate: Inflater::new(),
            crc: Crc::new(),
            adler: 1,
            edge: Vec::new(),
            used: 0,
            pushed: 0,
        }
    }

    fn push(&mut self, data: &[u8]) {
        self.pushed += data.len() as u64;
        match self.stage {
            Stage::Body => self.inflate.push(data),
            _ => self.edge.extend_from_slice(data),
        }
    }

    fn finished(&self) -> bool {
        self.stage == Stage::End
    }

    /// Runs until `want` output bytes are waiting or more input is needed.
    fn run(&mut self, want: usize) -> io::Result<()> {
        loop {
            match self.stage {
                Stage::End => return Ok(()),
                Stage::Header => {
                    let Some(n) = self.header()? else { return Ok(()) };
                    let rest = self.edge.split_off(n);
                    self.edge.clear();
                    let pending = self.inflate.pending().to_vec();
                    self.inflate = Inflater::new();
                    self.inflate.out = pending;
                    self.inflate.push(&rest);
                    self.stage = Stage::Body;
                }
                Stage::Body => {
                    let before = self.inflate.out.len();
                    self.inflate.step(want)?;
                    let made = &self.inflate.out[before..];
                    self.crc.update(made);
                    if self.format == Format::Zlib {
                        self.adler = adler32(self.adler, made);
                    }
                    if !self.inflate.done() {
                        return Ok(());
                    }
                    self.edge = self.inflate.rest().to_vec();
                    self.stage = if self.format == Format::Raw { Stage::End } else { Stage::Trailer };
                    if self.stage == Stage::End {
                        self.used = self.pushed - self.edge.len() as u64;
                    }
                }
                Stage::Trailer => {
                    let need = if self.format == Format::Zlib { 4 } else { 8 };
                    if self.edge.len() < need {
                        return Ok(());
                    }
                    if self.format == Format::Zlib {
                        if u32::from_be_bytes(self.edge[..4].try_into().expect("4 bytes")) != self.adler {
                            return Err(corrupt("the Adler-32 check fails"));
                        }
                    } else {
                        let crc = u32::from_le_bytes(self.edge[..4].try_into().expect("4 bytes"));
                        let size = u32::from_le_bytes(self.edge[4..8].try_into().expect("4 bytes"));
                        if crc != self.crc.sum() || size != self.crc.amount() {
                            return Err(corrupt("the gzip check fails"));
                        }
                    }
                    self.edge.drain(..need);
                    self.used = self.pushed - self.edge.len() as u64;
                    if self.format == (Format::Gzip { multi: true }) {
                        self.crc = Crc::new();
                        self.stage = Stage::Header;
                        continue;
                    }
                    self.stage = Stage::End;
                }
            }
        }
    }

    /// The header's length once all of it is in `edge`.
    fn header(&self) -> io::Result<Option<usize>> {
        let h = &self.edge;
        match self.format {
            Format::Raw => Ok(Some(0)),
            Format::Zlib => {
                if h.len() < 2 {
                    return Ok(None);
                }
                if h[0] & 0x0f != 8 || !((h[0] as u16) << 8 | h[1] as u16).is_multiple_of(31) {
                    return Err(corrupt("not a zlib stream"));
                }
                if h[1] & 0x20 != 0 {
                    return Err(corrupt("a zlib preset dictionary is not supported"));
                }
                Ok(Some(2))
            }
            Format::Gzip { .. } => {
                if h.len() < 10 {
                    return Ok(None);
                }
                if h[0] != 0x1f || h[1] != 0x8b || h[2] != 8 {
                    return Err(corrupt("not a gzip stream"));
                }
                let flags = h[3];
                let mut at = 10;
                if flags & 4 != 0 {
                    if h.len() < at + 2 {
                        return Ok(None);
                    }
                    at += 2 + u16::from_le_bytes([h[at], h[at + 1]]) as usize;
                }
                for flag in [8u8, 16] {
                    if flags & flag != 0 {
                        match h.get(at..).and_then(|r| r.iter().position(|&b| b == 0)) {
                            Some(p) => at += p + 1,
                            None => return Ok(None),
                        }
                    }
                }
                if flags & 2 != 0 {
                    at += 2;
                }
                Ok(if h.len() >= at { Some(at) } else { None })
            }
        }
    }
}

/// Decoders that pull compressed bytes from a reader.
pub mod read {
    use super::*;

    struct Reader<R> {
        inner: R,
        decoder: Decoder,
        eof: bool,
    }

    impl<R: Read> Reader<R> {
        fn new(inner: R, format: Format) -> Self {
            Reader { inner, decoder: Decoder::new(format), eof: false }
        }

        pub fn into_inner(self) -> R {
            self.inner
        }
    }

    impl<R: Read> Read for Reader<R> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if buf.is_empty() {
                return Ok(0);
            }
            loop {
                self.decoder.run(buf.len())?;
                let pending = self.decoder.inflate.pending();
                if !pending.is_empty() {
                    let n = pending.len().min(buf.len());
                    buf[..n].copy_from_slice(&pending[..n]);
                    self.decoder.inflate.take_out(n);
                    return Ok(n);
                }
                if self.decoder.finished() {
                    return Ok(0);
                }
                if self.eof {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the compressed data is cut short"));
                }
                let mut chunk = [0u8; 16 * 1024];
                let n = self.inner.read(&mut chunk)?;
                if n == 0 {
                    self.eof = true;
                    if self.decoder.format == (Format::Gzip { multi: true })
                        && self.decoder.stage == Stage::Header
                        && self.decoder.edge.is_empty()
                    {
                        return Ok(0);
                    }
                }
                self.decoder.push(&chunk[..n]);
            }
        }
    }

    macro_rules! reader {
        ($($name:ident => $format:expr),*) => {$(
            pub struct $name<R>(Reader<R>);

            impl<R: Read> $name<R> {
                pub fn new(inner: R) -> Self {
                    $name(Reader::new(inner, $format))
                }

                pub fn into_inner(self) -> R {
                    self.0.into_inner()
                }
            }

            impl<R: Read> Read for $name<R> {
                fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                    self.0.read(buf)
                }
            }
        )*};
    }

    reader!(DeflateDecoder => Format::Raw, ZlibDecoder => Format::Zlib, GzDecoder => Format::Gzip { multi: false }, MultiGzDecoder => Format::Gzip { multi: true });
}

/// Encoders and decoders that push into a writer.
pub mod write {
    use super::*;

    /// Collects what is written and compresses it into `inner` when finished (or dropped).
    /// Current limit: the input is held until finish, so memory grows with it; stream block by block if large inputs matter.
    struct Encoder<W: Write> {
        inner: Option<W>,
        done: bool,
        data: Vec<u8>,
        level: Compression,
        format: Format,
    }

    impl<W: Write> Encoder<W> {
        fn new(inner: W, level: Compression, format: Format) -> Self {
            Encoder { inner: Some(inner), done: false, data: Vec::new(), level, format }
        }

        pub fn get_ref(&self) -> &W {
            self.inner.as_ref().expect("the encoder is finished")
        }

        pub fn try_finish(&mut self) -> io::Result<()> {
            if self.done {
                return Ok(());
            }
            if let Some(w) = self.inner.as_mut() {
                self.done = true;
                let data = std::mem::take(&mut self.data);
                w.write_all(&wrap(&data, self.level, self.format))?;
                w.flush()?;
            }
            Ok(())
        }

        pub fn finish(mut self) -> io::Result<W> {
            self.try_finish()?;
            Ok(self.inner.take().expect("the encoder is finished"))
        }
    }

    impl<W: Write> Write for Encoder<W> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.data.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl<W: Write> Drop for Encoder<W> {
        fn drop(&mut self) {
            if self.inner.is_some() && !self.done {
                let _ = self.try_finish();
            }
        }
    }

    /// Decompresses what is written into `inner` as it arrives.
    struct Decoder<W: Write> {
        inner: W,
        decoder: super::Decoder,
    }

    impl<W: Write> Decoder<W> {
        fn new(inner: W, format: Format) -> Self {
            Decoder { inner, decoder: super::Decoder::new(format) }
        }

        pub fn get_mut(&mut self) -> &mut W {
            &mut self.inner
        }

        fn drain(&mut self) -> io::Result<()> {
            loop {
                self.decoder.run(64 * 1024)?;
                let pending = self.decoder.inflate.pending();
                if pending.is_empty() {
                    return Ok(());
                }
                let n = pending.len();
                self.inner.write_all(pending)?;
                self.decoder.inflate.take_out(n);
            }
        }

        pub fn try_finish(&mut self) -> io::Result<()> {
            self.drain()?;
            if self.decoder.finished() {
                Ok(())
            } else {
                Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the compressed data is cut short"))
            }
        }

        pub fn finish(mut self) -> io::Result<W> {
            self.try_finish()?;
            Ok(self.inner)
        }
    }

    impl<W: Write> Write for Decoder<W> {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.decoder.push(buf);
            self.drain()?;
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()
        }
    }

    macro_rules! encoder {
        ($($name:ident => $format:expr),*) => {$(
            pub struct $name<W: Write>(Encoder<W>);

            impl<W: Write> $name<W> {
                pub fn new(inner: W, level: Compression) -> Self {
                    $name(Encoder::new(inner, level, $format))
                }

                pub fn get_ref(&self) -> &W {
                    self.0.get_ref()
                }

                pub fn try_finish(&mut self) -> io::Result<()> {
                    self.0.try_finish()
                }

                pub fn finish(self) -> io::Result<W> {
                    self.0.finish()
                }
            }

            impl<W: Write> Write for $name<W> {
                fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                    self.0.write(buf)
                }

                fn flush(&mut self) -> io::Result<()> {
                    self.0.flush()
                }
            }
        )*};
    }

    macro_rules! decoder {
        ($($name:ident => $format:expr),*) => {$(
            pub struct $name<W: Write>(Decoder<W>);

            impl<W: Write> $name<W> {
                pub fn new(inner: W) -> Self {
                    $name(Decoder::new(inner, $format))
                }

                pub fn get_mut(&mut self) -> &mut W {
                    self.0.get_mut()
                }

                pub fn try_finish(&mut self) -> io::Result<()> {
                    self.0.try_finish()
                }

                pub fn finish(self) -> io::Result<W> {
                    self.0.finish()
                }
            }

            impl<W: Write> Write for $name<W> {
                fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                    self.0.write(buf)
                }

                fn flush(&mut self) -> io::Result<()> {
                    self.0.flush()
                }
            }
        )*};
    }

    encoder!(DeflateEncoder => Format::Raw, ZlibEncoder => Format::Zlib, GzEncoder => Format::Gzip { multi: false });
    decoder!(ZlibDecoder => Format::Zlib, GzDecoder => Format::Gzip { multi: false });
}

/// Inflates one zlib stream at the start of `next` chunks (as from a pack file), stopping at its end. Returns the
/// data and how many input bytes the stream took. Fails when the output would pass `limit`.
pub fn inflate_zlib_prefix(
    mut next: impl FnMut(&mut [u8]) -> io::Result<usize>,
    limit: usize,
) -> io::Result<(Vec<u8>, u64)> {
    let mut d = Decoder::new(Format::Zlib);
    let mut chunk = vec![0u8; 16 * 1024];
    let mut out = Vec::new();
    loop {
        d.run(64 * 1024)?;
        let pending = d.inflate.pending();
        if out.len() + pending.len() > limit {
            return Err(corrupt("the data is larger than expected"));
        }
        out.extend_from_slice(pending);
        let n = pending.len();
        d.inflate.take_out(n);
        if d.finished() {
            return Ok((out, d.used));
        }
        if n == 0 {
            let got = next(&mut chunk)?;
            if got == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the compressed data is cut short"));
            }
            d.push(&chunk[..got]);
        }
    }
}

/// ---------------------------------------------------------------------------------------------------------------
/// Deflate
/// How hard the encoder looks for matches: 0 stores, 1 is fastest, 9 is smallest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Compression(u32);

impl Compression {
    pub const fn new(level: u32) -> Compression {
        Compression(if level > 9 { 9 } else { level })
    }

    pub const fn none() -> Compression {
        Compression(0)
    }

    pub const fn fast() -> Compression {
        Compression(1)
    }

    pub const fn best() -> Compression {
        Compression(9)
    }

    pub fn level(&self) -> u32 {
        self.0
    }
}

impl Default for Compression {
    fn default() -> Compression {
        Compression(6)
    }
}

struct Bits {
    out: Vec<u8>,
    acc: u64,
    n: u32,
}

impl Bits {
    fn put(&mut self, value: u32, bits: u32) {
        self.acc |= (value as u64) << self.n;
        self.n += bits;
        while self.n >= 8 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }

    fn code(&mut self, code: u16, len: u8) {
        self.put((code as u32).reverse_bits() >> (32 - len as u32), len as u32);
    }

    fn align(&mut self) {
        if self.n > 0 {
            self.out.push(self.acc as u8);
            self.acc = 0;
            self.n = 0;
        }
    }
}

#[derive(Clone, Copy)]
enum Token {
    Literal(u8),
    Match(u16, u16),
}

fn len_code(len: usize) -> usize {
    LEN_BASE.iter().rposition(|&b| b as usize <= len).unwrap_or(0)
}

fn dist_code(dist: usize) -> usize {
    DIST_BASE.iter().rposition(|&b| b as usize <= dist).unwrap_or(0)
}

/// Code lengths for `freq`, none longer than `limit` (frequencies are halved until the tree fits).
fn lengths(freq: &[u32], limit: u8) -> Vec<u8> {
    let mut f: Vec<u32> = freq.to_vec();
    loop {
        let used: Vec<usize> = (0..f.len()).filter(|&i| f[i] > 0).collect();
        let mut out = vec![0u8; f.len()];
        if used.len() <= 1 {
            for &i in &used {
                out[i] = 1;
            }
            return out;
        }
        let mut parent = vec![usize::MAX; used.len() * 2];
        let mut heap: BinaryHeap<Reverse<(u64, usize)>> =
            used.iter().enumerate().map(|(k, &i)| Reverse((f[i] as u64, k))).collect();
        let mut next = used.len();
        while heap.len() > 1 {
            let Reverse((a, x)) = heap.pop().expect("two nodes");
            let Reverse((b, y)) = heap.pop().expect("two nodes");
            parent[x] = next;
            parent[y] = next;
            heap.push(Reverse((a + b, next)));
            next += 1;
        }
        let mut depth = vec![0u8; next];
        for node in (0..next - 1).rev() {
            depth[node] = depth[parent[node]] + 1;
        }
        if used.iter().enumerate().all(|(k, _)| depth[k] <= limit) {
            for (k, &i) in used.iter().enumerate() {
                out[i] = depth[k];
            }
            return out;
        }
        for v in f.iter_mut().filter(|v| **v > 0) {
            *v = (*v / 2).max(1);
        }
    }
}

fn codes(lengths: &[u8]) -> Vec<u16> {
    let mut count = [0u16; 16];
    for &l in lengths {
        count[l as usize] += 1;
    }
    count[0] = 0;
    let mut next = [0u16; 16];
    let mut code = 0u16;
    for len in 1..16 {
        code = (code + count[len - 1]) << 1;
        next[len] = code;
    }
    lengths
        .iter()
        .map(|&l| {
            if l == 0 {
                0
            } else {
                let c = next[l as usize];
                next[l as usize] += 1;
                c
            }
        })
        .collect()
}

/// Run-length codes for the code lengths: (symbol, extra value, extra bits).
fn rle(lengths: &[u8]) -> Vec<(u8, u8, u8)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lengths.len() {
        let l = lengths[i];
        let mut run = 1;
        while i + run < lengths.len() && lengths[i + run] == l {
            run += 1;
        }
        let mut left = run;
        if l == 0 {
            while left >= 11 {
                let n = left.min(138);
                out.push((18, (n - 11) as u8, 7));
                left -= n;
            }
            if left >= 3 {
                out.push((17, (left - 3) as u8, 3));
                left = 0;
            }
        } else {
            out.push((l, 0, 0));
            left -= 1;
            while left >= 3 {
                let n = left.min(6);
                out.push((16, (n - 3) as u8, 2));
                left -= n;
            }
        }
        out.extend(std::iter::repeat_n((l, 0, 0), left));
        i += run;
    }
    out
}

fn common(a: &[u8], b: &[u8]) -> usize {
    let mut length = 0;
    for (x, y) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        let differ =
            u64::from_le_bytes(x.try_into().unwrap_or_default()) ^ u64::from_le_bytes(y.try_into().unwrap_or_default());
        if differ != 0 {
            return length + differ.trailing_zeros() as usize / 8;
        }
        length += 8;
    }
    length + a[length..].iter().zip(&b[length..]).take_while(|(x, y)| x == y).count()
}

fn lz77(data: &[u8], level: u32) -> Vec<Token> {
    let chain = match level {
        1 => 4,
        2..=3 => 8,
        4..=5 => 16,
        6 => 64,
        7..=8 => 128,
        _ => 256,
    };
    let lazy = level >= 4;
    let mut tokens = Vec::with_capacity(data.len() / 2);
    let mut head = vec![usize::MAX; 1 << 15];
    let mut prev = vec![usize::MAX; WINDOW];
    let hash = |i: usize| ((data[i] as usize) << 10 ^ (data[i + 1] as usize) << 5 ^ data[i + 2] as usize) & 0x7fff;
    let insert = |i: usize, head: &mut [usize], prev: &mut [usize]| {
        if i + 2 < data.len() {
            let h = hash(i);
            prev[i % WINDOW] = head[h];
            head[h] = i;
        }
    };
    let find = |i: usize, head: &[usize], prev: &[usize]| -> (usize, usize) {
        let (mut best, mut at) = (0, 0);
        if i + 2 >= data.len() {
            return (0, 0);
        }
        let max = (data.len() - i).min(258);
        let mut j = head[hash(i)];
        for _ in 0..chain {
            if j == usize::MAX || j >= i || i - j >= WINDOW {
                break;
            }
            if data[j + best.min(max - 1)] == data[i + best.min(max - 1)] {
                let l = common(&data[j..j + max], &data[i..i + max]);
                if l > best {
                    (best, at) = (l, i - j);
                    if l == max {
                        break;
                    }
                }
            }
            j = prev[j % WINDOW];
        }
        (best, at)
    };
    let mut i = 0;
    while i < data.len() {
        let (best, at) = find(i, &head, &prev);
        if best < 3 {
            // A longer match starts one byte later: send this byte alone and take that one.
            tokens.push(Token::Literal(data[i]));
            insert(i, &mut head, &mut prev);
            i += 1;
            continue;
        }
        insert(i, &mut head, &mut prev);
        if lazy && best < 32 && i + 1 < data.len() && find(i + 1, &head, &prev).0 > best {
            tokens.push(Token::Literal(data[i]));
            i += 1;
            continue;
        }
        tokens.push(Token::Match(best as u16, at as u16));
        for k in i + 1..i + best {
            insert(k, &mut head, &mut prev);
        }
        i += best;
    }
    tokens
}

fn write_tokens(w: &mut Bits, tokens: &[Token], lit: (&[u16], &[u8]), dist: (&[u16], &[u8])) {
    for t in tokens {
        match *t {
            Token::Literal(b) => w.code(lit.0[b as usize], lit.1[b as usize]),
            Token::Match(len, d) => {
                let (len, d) = (len as usize, d as usize);
                let c = len_code(len);
                w.code(lit.0[257 + c], lit.1[257 + c]);
                w.put((len - LEN_BASE[c] as usize) as u32, LEN_EXTRA[c] as u32);
                let dc = dist_code(d);
                w.code(dist.0[dc], dist.1[dc]);
                w.put((d - DIST_BASE[dc] as usize) as u32, DIST_EXTRA[dc] as u32);
            }
        }
    }
    w.code(lit.0[256], lit.1[256]);
}

/// Raw DEFLATE of `data` at `level`.
pub fn deflate(data: &[u8], level: Compression) -> Vec<u8> {
    let mut w = Bits { out: Vec::with_capacity(data.len() / 3 + 64), acc: 0, n: 0 };
    if level.0 == 0 || data.is_empty() {
        let mut chunks = data.chunks(65535).peekable();
        if chunks.peek().is_none() {
            w.put(1, 1);
            w.put(0, 2);
            w.align();
            w.out.extend_from_slice(&[0, 0, 0xff, 0xff]);
        }
        while let Some(c) = chunks.next() {
            w.put(chunks.peek().is_none() as u32, 1);
            w.put(0, 2);
            w.align();
            w.out.extend_from_slice(&(c.len() as u16).to_le_bytes());
            w.out.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
            w.out.extend_from_slice(c);
        }
        return w.out;
    }
    let tokens = lz77(data, level.0);
    let (fixed_lit, fixed_dist) = fixed_lengths();
    let (fixed_lit_codes, fixed_dist_codes) = (codes(&fixed_lit), codes(&fixed_dist));
    let mut source = 0usize;
    let blocks: Vec<&[Token]> = tokens.chunks(16 * 1024).collect();
    for (b, block) in blocks.iter().enumerate() {
        let last = b + 1 == blocks.len();
        let raw_len: usize = block
            .iter()
            .map(|t| match t {
                Token::Literal(_) => 1,
                Token::Match(l, _) => *l as usize,
            })
            .sum();
        let raw = &data[source..source + raw_len];
        source += raw_len;
        let mut lf = vec![0u32; 286];
        let mut df = vec![0u32; 30];
        for t in block.iter() {
            match *t {
                Token::Literal(x) => lf[x as usize] += 1,
                Token::Match(l, d) => {
                    lf[257 + len_code(l as usize)] += 1;
                    df[dist_code(d as usize)] += 1;
                }
            }
        }
        lf[256] += 1;
        if df.iter().all(|&f| f == 0) {
            df[0] = 1;
        }
        let ll = lengths(&lf, 15);
        let dl = lengths(&df, 15);
        let hlit = 257 + ll[257..].iter().rposition(|&l| l != 0).map_or(0, |p| p + 1);
        let hdist = 1 + dl.iter().rposition(|&l| l != 0).unwrap_or(0);
        let mut all = ll[..hlit].to_vec();
        all.extend_from_slice(&dl[..hdist]);
        let runs = rle(&all);
        let mut cf = vec![0u32; 19];
        for r in &runs {
            cf[r.0 as usize] += 1;
        }
        let cl = lengths(&cf, 7);
        let hclen = 4 + CL_ORDER.iter().rposition(|&i| cl[i] != 0).map_or(0, |p| p + 1).saturating_sub(4);
        let body = |lit: &[u8], dist: &[u8]| -> u64 {
            let mut bits = 0u64;
            for (i, &f) in lf.iter().enumerate() {
                bits += f as u64 * (lit[i] as u64 + if i >= 257 { LEN_EXTRA[i - 257] as u64 } else { 0 });
            }
            for (i, &f) in df.iter().enumerate() {
                bits += f as u64 * (dist[i] as u64 + DIST_EXTRA[i] as u64);
            }
            bits
        };
        let dynamic_bits = 17
            + 3 * hclen as u64
            + runs.iter().map(|r| cl[r.0 as usize] as u64 + r.2 as u64).sum::<u64>()
            + body(&ll, &dl);
        let fixed_bits = 3 + body(&fixed_lit[..286], &fixed_dist);
        let stored_bits = (raw.len() as u64 + 5 * raw.len().div_ceil(65535).max(1) as u64) * 8 + 8;
        if stored_bits < dynamic_bits.min(fixed_bits) {
            let mut chunks = raw.chunks(65535).peekable();
            while let Some(c) = chunks.next() {
                w.put((last && chunks.peek().is_none()) as u32, 1);
                w.put(0, 2);
                w.align();
                w.out.extend_from_slice(&(c.len() as u16).to_le_bytes());
                w.out.extend_from_slice(&(!(c.len() as u16)).to_le_bytes());
                w.out.extend_from_slice(c);
            }
        } else if fixed_bits <= dynamic_bits {
            w.put(last as u32, 1);
            w.put(1, 2);
            write_tokens(&mut w, block, (&fixed_lit_codes, &fixed_lit), (&fixed_dist_codes, &fixed_dist));
        } else {
            w.put(last as u32, 1);
            w.put(2, 2);
            w.put((hlit - 257) as u32, 5);
            w.put((hdist - 1) as u32, 5);
            w.put((hclen - 4) as u32, 4);
            for &i in &CL_ORDER[..hclen] {
                w.put(cl[i] as u32, 3);
            }
            let cc = codes(&cl);
            for &(sym, extra, bits) in &runs {
                w.code(cc[sym as usize], cl[sym as usize]);
                w.put(extra as u32, bits as u32);
            }
            write_tokens(&mut w, block, (&codes(&ll), &ll), (&codes(&dl), &dl));
        }
    }
    w.align();
    w.out
}

fn wrap(data: &[u8], level: Compression, format: Format) -> Vec<u8> {
    match format {
        Format::Raw => deflate(data, level),
        Format::Zlib => {
            let flevel = match level.0 {
                0..=1 => 0,
                2..=5 => 1,
                6 => 2,
                _ => 3,
            };
            let cmf = 0x78u16;
            let mut flg = (flevel as u16) << 6;
            flg += 31 - ((cmf << 8) | flg) % 31;
            let mut out = vec![cmf as u8, flg as u8];
            out.extend_from_slice(&deflate(data, level));
            out.extend_from_slice(&adler32(1, data).to_be_bytes());
            out
        }
        Format::Gzip { .. } => {
            let xfl = match level.0 {
                9 => 2,
                1 => 4,
                _ => 0,
            };
            let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, xfl, 255];
            out.extend_from_slice(&deflate(data, level));
            out.extend_from_slice(&crc32(data).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out
        }
    }
}

/// zlib-wrapped DEFLATE of `data`.
pub fn zlib(data: &[u8], level: Compression) -> Vec<u8> {
    wrap(data, level, Format::Zlib)
}

/// gzip-wrapped DEFLATE of `data`.
pub fn gzip(data: &[u8], level: Compression) -> Vec<u8> {
    wrap(data, level, Format::Gzip { multi: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut v = Vec::new();
        let mut x = 1u32;
        for i in 0..200_000u32 {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            v.push(if i % 7 == 0 { (x >> 16) as u8 } else { b"the quick brown fox "[(i % 20) as usize] });
        }
        v
    }

    #[test]
    fn round_trips_every_level_and_wrapper() {
        let data = sample();
        for level in [0, 1, 6, 9] {
            let raw = deflate(&data, Compression::new(level));
            let mut out = Vec::new();
            read::DeflateDecoder::new(&raw[..]).read_to_end(&mut out).unwrap();
            assert_eq!(out, data, "level {level}");
        }
        let z = zlib(&data, Compression::default());
        let mut out = Vec::new();
        read::ZlibDecoder::new(&z[..]).read_to_end(&mut out).unwrap();
        assert_eq!(out, data);
        let mut two = gzip(b"hello ", Compression::fast());
        two.extend(gzip(b"world", Compression::best()));
        let mut s = String::new();
        read::MultiGzDecoder::new(&two[..]).read_to_string(&mut s).unwrap();
        assert_eq!(s, "hello world");
        let mut d = write::GzDecoder::new(Vec::new());
        for piece in gzip(&data, Compression::default()).chunks(777) {
            d.write_all(piece).unwrap();
        }
        assert_eq!(d.finish().unwrap(), data);
        let mut tail = zlib(b"abc", Compression::default());
        tail.extend_from_slice(b"rest");
        let mut at = 0;
        let (out, used) = inflate_zlib_prefix(
            |buf| {
                let n = (tail.len() - at).min(3).min(buf.len());
                buf[..n].copy_from_slice(&tail[at..at + n]);
                at += n;
                Ok(n)
            },
            10,
        )
        .unwrap();
        assert_eq!((out.as_slice(), used as usize), (&b"abc"[..], tail.len() - 4));
    }

    #[test]
    fn bombs_stop_at_the_cap() {
        let bomb = zlib(&vec![0u8; 20 << 20], Compression::best());
        let mut out = Vec::new();
        read::ZlibDecoder::new(&bomb[..]).take(1000).read_to_end(&mut out).unwrap();
        assert_eq!(out.len(), 1000);
        assert!(bomb.len() < 64 * 1024);
    }
}
