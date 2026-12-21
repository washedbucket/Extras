//! A DEFLATE (RFC 1951) encoder: LZ77 matching over hash chains, then one dynamic Huffman block per run of symbols
//! (or a stored block when that is smaller). Level 0 stores; levels 1 to 9 search longer chains.

use crate::inflate::{DIST_BASE as D_BASE, DIST_EXTRA as D_EXTRA, LENGTH_BASE as LEN_BASE, LENGTH_EXTRA as LEN_EXTRA};

const WINDOW: usize = 32 * 1024;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const HASH_BITS: usize = 15;
const BLOCK_SYMBOLS: usize = 1 << 16;

struct BitWriter {
    out: Vec<u8>,
    bits: u64,
    count: u32,
}

impl BitWriter {
    fn put(&mut self, value: u32, n: u32) {
        self.bits |= (value as u64) << self.count;
        self.count += n;
        if self.count >= 32 {
            self.out.extend_from_slice(&(self.bits as u32).to_le_bytes());
            self.bits >>= 32;
            self.count -= 32;
        }
    }

    /// Huffman codes go out most significant bit first.
    fn put_code(&mut self, code: u16, len: u8) {
        if len > 0 {
            self.put(u32::from(code.reverse_bits() >> (16 - len)), u32::from(len));
        }
    }

    fn align(&mut self) {
        while self.count > 0 {
            self.out.push(self.bits as u8);
            self.bits >>= 8;
            self.count = self.count.saturating_sub(8);
        }
        self.bits = 0;
    }
}

#[derive(Clone, Copy)]
enum Sym {
    Lit(u8),
    Match { len: u16, dist: u16 },
}

fn len_code(len: usize) -> (usize, u32, u32) {
    let i = LEN_BASE.partition_point(|&b| b as usize <= len) - 1;
    (257 + i, LEN_EXTRA[i] as u32, (len - LEN_BASE[i] as usize) as u32)
}

fn dist_code(dist: usize) -> (usize, u32, u32) {
    let i = D_BASE.partition_point(|&b| b as usize <= dist) - 1;
    (i, D_EXTRA[i] as u32, (dist - D_BASE[i] as usize) as u32)
}

/// Code lengths for the given frequencies, at most `limit` bits. Over-deep trees are rebuilt from flattened counts,
/// which keeps the code valid at a small cost in size.
fn lengths(freqs: &[u32], limit: u8) -> Vec<u8> {
    let mut f: Vec<u64> = freqs.iter().map(|&x| x as u64).collect();
    loop {
        let l = huffman(&f);
        if l.iter().all(|&x| x <= limit) {
            return l;
        }
        for x in f.iter_mut().filter(|x| **x > 0) {
            *x = (*x >> 1) | 1;
        }
    }
}

fn huffman(freqs: &[u64]) -> Vec<u8> {
    let used: Vec<usize> = (0..freqs.len()).filter(|&i| freqs[i] > 0).collect();
    let mut out = vec![0u8; freqs.len()];
    match used.len() {
        0 => return out,
        1 => {
            out[used[0]] = 1;
            return out;
        }
        _ => {}
    }
    // Nodes: leaves first, then internal ones; parent links give each leaf its depth.
    let mut weight: Vec<u64> = used.iter().map(|&i| freqs[i]).collect();
    let mut parent = vec![usize::MAX; used.len()];
    let mut heap: std::collections::BinaryHeap<std::cmp::Reverse<(u64, usize)>> =
        weight.iter().enumerate().map(|(i, &w)| std::cmp::Reverse((w, i))).collect();
    while heap.len() > 1 {
        let std::cmp::Reverse((wa, a)) = heap.pop().expect("two nodes");
        let std::cmp::Reverse((wb, b)) = heap.pop().expect("two nodes");
        let n = weight.len();
        weight.push(wa + wb);
        parent.push(usize::MAX);
        parent[a] = n;
        parent[b] = n;
        heap.push(std::cmp::Reverse((wa + wb, n)));
    }
    for (leaf, &sym) in used.iter().enumerate() {
        let mut depth = 0u8;
        let mut node = leaf;
        while parent[node] != usize::MAX {
            node = parent[node];
            depth = depth.saturating_add(1);
        }
        out[sym] = depth;
    }
    out
}

/// Canonical codes from lengths (RFC 1951 3.2.2).
fn codes(lengths: &[u8]) -> Vec<u16> {
    let mut count = [0u16; 16];
    for &l in lengths {
        count[l as usize] += 1;
    }
    count[0] = 0;
    let mut next = [0u16; 16];
    let mut code = 0u16;
    for bits in 1..16 {
        code = (code + count[bits - 1]) << 1;
        next[bits] = code;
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

/// Run-length codes the literal/length and distance code lengths with symbols 16, 17 and 18.
fn rle(lengths: &[u8]) -> Vec<(u8, u8)> {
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
                out.push((18, (n - 11) as u8));
                left -= n;
            }
            if left >= 3 {
                out.push((17, (left - 3) as u8));
                left = 0;
            }
        } else {
            out.push((l, 0));
            left -= 1;
            while left >= 3 {
                let n = left.min(6);
                out.push((16, (n - 3) as u8));
                left -= n;
            }
        }
        for _ in 0..left {
            out.push((l, 0));
        }
        i += run;
    }
    out
}

fn write_block(w: &mut BitWriter, syms: &[Sym], raw: &[u8], last: bool) {
    let mut lit_freq = [0u32; 286];
    let mut dist_freq = [0u32; 30];
    for s in syms {
        match *s {
            Sym::Lit(b) => lit_freq[b as usize] += 1,
            Sym::Match { len, dist } => {
                lit_freq[len_code(len as usize).0] += 1;
                dist_freq[dist_code(dist as usize).0] += 1;
            }
        }
    }
    lit_freq[256] = 1;
    let lit_len = lengths(&lit_freq, 15);
    let mut dist_len = lengths(&dist_freq, 15);
    if dist_len.iter().all(|&l| l == 0) {
        // At least one distance code must exist.
        dist_len[0] = 1;
    }
    let hlit = 257.max(lit_len.iter().rposition(|&l| l > 0).map_or(0, |p| p + 1));
    let hdist = 1.max(dist_len.iter().rposition(|&l| l > 0).map_or(0, |p| p + 1));
    let mut all = lit_len[..hlit].to_vec();
    all.extend_from_slice(&dist_len[..hdist]);
    let runs = rle(&all);
    let mut cl_freq = [0u32; 19];
    for (s, _) in &runs {
        cl_freq[*s as usize] += 1;
    }
    let cl_len = lengths(&cl_freq, 7);
    const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
    let hclen = 4.max(ORDER.iter().rposition(|&i| cl_len[i] > 0).map_or(0, |p| p + 1));

    // Estimate the dynamic block's size; store instead if that is smaller.
    let mut bits: u64 = 3 + 14 + 3 * hclen as u64;
    for (s, _) in &runs {
        bits += cl_len[*s as usize] as u64
            + match s {
                16 => 2,
                17 => 3,
                18 => 7,
                _ => 0,
            };
    }
    for s in syms {
        bits += match *s {
            Sym::Lit(b) => lit_len[b as usize] as u64,
            Sym::Match { len, dist } => {
                let (lc, le, _) = len_code(len as usize);
                let (dc, de, _) = dist_code(dist as usize);
                lit_len[lc] as u64 + le as u64 + dist_len[dc] as u64 + de as u64
            }
        };
    }
    bits += lit_len[256] as u64;
    let stored_bits = (raw.len() as u64 + 5 * raw.len().div_ceil(65535).max(1) as u64) * 8;
    if stored_bits < bits {
        write_stored(w, raw, last);
        return;
    }

    let lit_codes = codes(&lit_len);
    let dist_codes = codes(&dist_len);
    let cl_codes = codes(&cl_len);
    w.put(last as u32, 1);
    w.put(2, 2);
    w.put((hlit - 257) as u32, 5);
    w.put((hdist - 1) as u32, 5);
    w.put((hclen - 4) as u32, 4);
    for &i in ORDER.iter().take(hclen) {
        w.put(cl_len[i] as u32, 3);
    }
    for (s, extra) in &runs {
        w.put_code(cl_codes[*s as usize], cl_len[*s as usize]);
        match s {
            16 => w.put(*extra as u32, 2),
            17 => w.put(*extra as u32, 3),
            18 => w.put(*extra as u32, 7),
            _ => {}
        }
    }
    for s in syms {
        match *s {
            Sym::Lit(b) => w.put_code(lit_codes[b as usize], lit_len[b as usize]),
            Sym::Match { len, dist } => {
                let (lc, le, lv) = len_code(len as usize);
                w.put_code(lit_codes[lc], lit_len[lc]);
                w.put(lv, le);
                let (dc, de, dv) = dist_code(dist as usize);
                w.put_code(dist_codes[dc], dist_len[dc]);
                w.put(dv, de);
            }
        }
    }
    w.put_code(lit_codes[256], lit_len[256]);
}

fn write_stored(w: &mut BitWriter, raw: &[u8], last: bool) {
    let chunks: Vec<&[u8]> = if raw.is_empty() { vec![&[][..]] } else { raw.chunks(65535).collect() };
    let n = chunks.len();
    for (i, chunk) in chunks.into_iter().enumerate() {
        w.put((last && i + 1 == n) as u32, 1);
        w.put(0, 2);
        w.align();
        let len = chunk.len() as u16;
        w.out.extend_from_slice(&len.to_le_bytes());
        w.out.extend_from_slice(&(!len).to_le_bytes());
        w.out.extend_from_slice(chunk);
    }
}

fn hash(d: &[u8], i: usize) -> usize {
    ((d[i] as usize) << 10 ^ (d[i + 1] as usize) << 5 ^ d[i + 2] as usize) & ((1 << HASH_BITS) - 1)
}

/// Input that one thread compresses on its own.
const PART: usize = 1 << 18;

/// Compresses `data` as one raw DEFLATE stream. Long input is cut into parts that are compressed on all cores, each
/// matching into the window before it and ending on a byte boundary, so that they join into one stream. The parts'
/// size is fixed, so the output is the same on any machine.
pub fn deflate(data: &[u8], level: u32) -> Vec<u8> {
    let count = data.len().div_ceil(PART);
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(count);
    if level == 0 || threads <= 1 && count <= 1 {
        return part(data, 0, level, true);
    }
    let one = |n: usize| {
        let from = n * PART;
        let start = from.saturating_sub(WINDOW);
        let end = (from + PART).min(data.len());
        part(&data[start..end], from - start, level, n + 1 == count)
    };
    let share = count.div_ceil(threads.max(1));
    std::thread::scope(|scope| {
        let one = &one;
        let running: Vec<_> = (0..count)
            .step_by(share)
            .map(|first| scope.spawn(move || (first..(first + share).min(count)).flat_map(one).collect::<Vec<u8>>()))
            .collect();
        running.into_iter().flat_map(|t| t.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))).collect()
    })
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

/// Level 1: one candidate per four-byte hash and no chains, for callers that want speed, such as PNG.
fn fast(data: &[u8], from: usize, mut w: BitWriter, last: bool) -> Vec<u8> {
    let word = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().expect("4 bytes"));
    let slot = |v: u32| (v.wrapping_mul(2_654_435_761) >> (32 - HASH_BITS)) as usize;
    let mut head = vec![usize::MAX; 1 << HASH_BITS];
    // A few positions of the window before are enough to carry matches across the part's edge.
    for pos in from.saturating_sub(256)..from {
        if pos + 4 <= data.len() {
            head[slot(word(pos))] = pos;
        }
    }
    let mut syms: Vec<Sym> = Vec::with_capacity(BLOCK_SYMBOLS);
    let (mut block_start, mut i) = (from, from);
    while i < data.len() {
        let mut length = 0;
        let mut distance = 0;
        if i + 4 <= data.len() {
            let v = word(i);
            let candidate = std::mem::replace(&mut head[slot(v)], i);
            if candidate != usize::MAX && i - candidate <= WINDOW && word(candidate) == v {
                let max = MAX_MATCH.min(data.len() - i);
                length = common(&data[candidate..candidate + max], &data[i..i + max]);
                distance = i - candidate;
            }
        }
        if length >= 4 {
            syms.push(Sym::Match { len: length as u16, dist: distance as u16 });
            i += length;
        } else {
            syms.push(Sym::Lit(data[i]));
            i += 1;
        }
        if syms.len() >= BLOCK_SYMBOLS {
            write_block(&mut w, &syms, &data[block_start..i], false);
            syms.clear();
            block_start = i;
        }
    }
    write_block(&mut w, &syms, &data[block_start..], last);
    if !last {
        write_stored(&mut w, &[], false);
    }
    w.align();
    w.out
}

/// Compresses `data[from..]`, matching into what is before it. A part that is not the `last` ends with an empty
/// stored block, which leaves the output on a byte boundary.
fn part(data: &[u8], from: usize, level: u32, last: bool) -> Vec<u8> {
    let mut w = BitWriter { out: Vec::with_capacity((data.len() - from) / 2 + 64), bits: 0, count: 0 };
    if level == 0 {
        write_stored(&mut w, &data[from..], last);
        w.align();
        return w.out;
    }
    if level == 1 {
        return fast(data, from, w, last);
    }
    let chain = match level {
        2 => 8,
        3 => 16,
        4 => 32,
        5 => 64,
        6 => 128,
        7 => 256,
        8 => 1024,
        _ => 4096,
    };
    let good_enough = if level >= 8 { MAX_MATCH } else { 32 + level as usize * 16 };
    let mut head = vec![usize::MAX; 1 << HASH_BITS];
    let mut prev = vec![usize::MAX; WINDOW];
    let mut syms: Vec<Sym> = Vec::with_capacity(BLOCK_SYMBOLS);
    let mut block_start = from;
    let mut i = from;
    let insert = |head: &mut Vec<usize>, prev: &mut Vec<usize>, pos: usize| {
        if pos + MIN_MATCH <= data.len() {
            let h = hash(data, pos);
            prev[pos % WINDOW] = head[h];
            head[h] = pos;
        }
    };
    for pos in 0..from {
        insert(&mut head, &mut prev, pos);
    }
    while i < data.len() {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;
        if i + MIN_MATCH <= data.len() {
            let mut candidate = head[hash(data, i)];
            let mut tries = chain;
            let max = MAX_MATCH.min(data.len() - i);
            while candidate != usize::MAX && tries > 0 && i - candidate <= WINDOW && candidate < i {
                let worth = best_len < max && data[candidate + best_len] == data[i + best_len];
                let l = if worth { common(&data[candidate..candidate + max], &data[i..i + max]) } else { 0 };
                if l > best_len {
                    best_len = l;
                    best_dist = i - candidate;
                    if l >= good_enough {
                        break;
                    }
                }
                let next = prev[candidate % WINDOW];
                if next == usize::MAX || next >= candidate {
                    break;
                }
                candidate = next;
                tries -= 1;
            }
        }
        if best_len >= MIN_MATCH {
            syms.push(Sym::Match { len: best_len as u16, dist: best_dist as u16 });
            // Deep inside a long match the positions add little: the next repeat is found through its start.
            let indexed = match level {
                2 if best_len > 16 => 4,
                3..=6 if best_len > 64 => 64,
                _ => best_len,
            };
            for k in 0..indexed {
                insert(&mut head, &mut prev, i + k);
            }
            i += best_len;
        } else {
            syms.push(Sym::Lit(data[i]));
            insert(&mut head, &mut prev, i);
            i += 1;
        }
        if syms.len() >= BLOCK_SYMBOLS {
            write_block(&mut w, &syms, &data[block_start..i], false);
            syms.clear();
            block_start = i;
        }
    }
    write_block(&mut w, &syms, &data[block_start..], last);
    if !last {
        write_stored(&mut w, &[], false);
    }
    w.align();
    w.out
}
