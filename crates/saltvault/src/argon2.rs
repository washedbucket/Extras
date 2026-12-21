//! Argon2id (RFC 9106, version 0x13), the key stretching behind recovery files. Lanes of one slice are filled on
//! separate threads, as the design allows: within a slice a lane only reads its own blocks and other lanes'
//! finished slices.

use crate::blake2b::blake2b;

/// u64 words per 1 KiB block
const BLOCK: usize = 128;
const SLICES: u32 = 4;
type Block = [u64; BLOCK];

/// Argon2's variable-length hash H'.
fn long_hash(input: &[&[u8]], out: &mut [u8]) {
    let mut message = (out.len() as u32).to_le_bytes().to_vec();
    input.iter().for_each(|part| message.extend_from_slice(part));
    if out.len() <= 64 {
        blake2b(&message, out);
        return;
    }
    let mut v = [0u8; 64];
    blake2b(&message, &mut v);
    let r = out.len().div_ceil(32) - 2;
    out[..32].copy_from_slice(&v[..32]);
    for i in 1..r {
        let previous = v;
        blake2b(&previous, &mut v);
        out[32 * i..32 * i + 32].copy_from_slice(&v[..32]);
    }
    let previous = v;
    blake2b(&previous, &mut out[32 * r..]);
}

#[inline(always)]
fn bla_mka(x: u64, y: u64) -> u64 {
    x.wrapping_add(y).wrapping_add(2u64.wrapping_mul((x & 0xffff_ffff) * (y & 0xffff_ffff)))
}

#[inline(always)]
fn g(v: &mut Block, a: usize, b: usize, c: usize, d: usize) {
    v[a] = bla_mka(v[a], v[b]);
    v[d] = (v[d] ^ v[a]).rotate_right(32);
    v[c] = bla_mka(v[c], v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(24);
    v[a] = bla_mka(v[a], v[b]);
    v[d] = (v[d] ^ v[a]).rotate_right(16);
    v[c] = bla_mka(v[c], v[d]);
    v[b] = (v[b] ^ v[c]).rotate_right(63);
}

#[inline(always)]
fn round(v: &mut Block, i: [usize; 16]) {
    g(v, i[0], i[4], i[8], i[12]);
    g(v, i[1], i[5], i[9], i[13]);
    g(v, i[2], i[6], i[10], i[14]);
    g(v, i[3], i[7], i[11], i[15]);
    g(v, i[0], i[5], i[10], i[15]);
    g(v, i[1], i[6], i[11], i[12]);
    g(v, i[2], i[7], i[8], i[13]);
    g(v, i[3], i[4], i[9], i[14]);
}

/// next = G(previous ⊕ reference) ⊕ previous ⊕ reference (⊕ next when `xor`).
#[inline(always)]
fn fill_any(previous: &Block, reference: &Block, next: &mut Block, xor: bool) {
    let mut r: Block = std::array::from_fn(|i| previous[i] ^ reference[i]);
    let mut keep = r;
    if xor {
        keep.iter_mut().zip(next.iter()).for_each(|(k, n)| *k ^= n);
    }
    for row in 0..8 {
        round(&mut r, std::array::from_fn(|j| 16 * row + j));
    }
    for col in 0..8 {
        round(&mut r, std::array::from_fn(|j| 2 * col + (j / 2) * 16 + (j % 2)));
    }
    next.iter_mut().zip(keep.iter().zip(r.iter())).for_each(|(n, (k, x))| *n = k ^ x);
}

/// The same code built for AVX2, so the compiler may use the wider registers.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn fill_avx2(previous: &Block, reference: &Block, next: &mut Block, xor: bool) {
    fill_any(previous, reference, next, xor);
}

fn fill(previous: &Block, reference: &Block, next: &mut Block, xor: bool) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has AVX2.
        return unsafe { fill_avx2(previous, reference, next, xor) };
    }
    fill_any(previous, reference, next, xor);
}

struct Memory(*mut Block);
unsafe impl Send for Memory {}
unsafe impl Sync for Memory {}

/// Argon2id of `password` and `salt` into `out` (4 bytes or more): `memory` KiB, `passes` iterations, `lanes`
/// degrees of parallelism. Panics on parameters outside RFC 9106's limits.
pub fn argon2id(password: &[u8], salt: &[u8], memory: u32, passes: u32, lanes: u32, out: &mut [u8]) {
    assert!(
        lanes >= 1 && passes >= 1 && out.len() >= 4 && salt.len() >= 8 && memory >= 8 * lanes,
        "Argon2 parameters out of range"
    );
    let mut h0_input = Vec::with_capacity(64 + password.len() + salt.len());
    for value in [lanes, out.len() as u32, memory, passes, 0x13, 2] {
        h0_input.extend_from_slice(&value.to_le_bytes());
    }
    for part in [password, salt, &[], &[]] {
        h0_input.extend_from_slice(&(part.len() as u32).to_le_bytes());
        h0_input.extend_from_slice(part);
    }
    let mut h0 = [0u8; 64];
    blake2b(&h0_input, &mut h0);
    crate::zeroize::Zeroize::zeroize(&mut h0_input);

    let blocks = (memory / (4 * lanes) * 4 * lanes) as usize;
    let lane_length = blocks / lanes as usize;
    let segment = lane_length / SLICES as usize;
    let mut memory_blocks: Vec<Block> = vec![[0u64; BLOCK]; blocks];
    let mut bytes = [0u8; 1024];
    for lane in 0..lanes as usize {
        for column in 0..2u32 {
            long_hash(&[&h0, &column.to_le_bytes(), &(lane as u32).to_le_bytes()], &mut bytes);
            let block = &mut memory_blocks[lane * lane_length + column as usize];
            for (w, chunk) in block.iter_mut().zip(bytes.as_chunks::<8>().0.iter()) {
                *w = u64::from_le_bytes(*chunk);
            }
        }
    }

    let base = Memory(memory_blocks.as_mut_ptr());
    let base = &base;
    for pass in 0..passes {
        for slice in 0..SLICES {
            let run = |lane: usize| {
                // SAFETY: this lane writes only its own segment of this slice and reads blocks that no other
                // thread writes during the slice (Argon2's reference area excludes other lanes' current segment).
                unsafe { fill_segment(base.0, pass, slice, lane, lanes as usize, lane_length, segment, blocks, passes) }
            };
            if lanes == 1 {
                run(0);
            } else {
                std::thread::scope(|scope| {
                    for lane in 0..lanes as usize {
                        scope.spawn(move || run(lane));
                    }
                });
            }
        }
    }

    let mut last = memory_blocks[lane_length - 1];
    for lane in 1..lanes as usize {
        last.iter_mut().zip(memory_blocks[lane * lane_length + lane_length - 1].iter()).for_each(|(a, b)| *a ^= b);
    }
    for (chunk, w) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(last.iter()) {
        chunk.copy_from_slice(&w.to_le_bytes());
    }
    long_hash(&[&bytes], out);
    crate::zeroize::Zeroize::zeroize(&mut bytes[..]);
    for block in memory_blocks.iter_mut() {
        crate::zeroize::Zeroize::zeroize(&mut block[..]);
    }
}

/// SAFETY: indices are inside the allocation; `current` differs from both blocks read (see the caller).
#[allow(clippy::too_many_arguments)]
unsafe fn fill_segment(
    memory: *mut Block,
    pass: u32,
    slice: u32,
    lane: usize,
    lanes: usize,
    lane_length: usize,
    segment: usize,
    blocks: usize,
    passes: u32,
) {
    let independent = pass == 0 && slice < SLICES / 2;
    let zero = [0u64; BLOCK];
    let mut input = [0u64; BLOCK];
    let mut addresses = [0u64; BLOCK];
    let next_addresses = |input: &mut Block, addresses: &mut Block| {
        input[6] += 1;
        let mut first = [0u64; BLOCK];
        fill(&zero, input, &mut first, false);
        fill(&zero, &first.clone(), addresses, false);
    };
    if independent {
        input[..6].copy_from_slice(&[pass as u64, lane as u64, slice as u64, blocks as u64, passes as u64, 2]);
    }
    let start = if pass == 0 && slice == 0 {
        if independent {
            next_addresses(&mut input, &mut addresses);
        }
        2
    } else {
        0
    };
    let mut current = lane * lane_length + slice as usize * segment + start;
    let mut previous = if current.is_multiple_of(lane_length) { current + lane_length - 1 } else { current - 1 };
    #[allow(clippy::explicit_counter_loop)]
    for index in start..segment {
        if current % lane_length == 1 {
            previous = current - 1;
        }
        let random = if independent {
            if index % BLOCK == 0 {
                next_addresses(&mut input, &mut addresses);
            }
            addresses[index % BLOCK]
        } else {
            unsafe { (*memory.add(previous))[0] }
        };
        let reference_lane = if pass == 0 && slice == 0 { lane } else { ((random >> 32) as usize) % lanes };
        let same = reference_lane == lane;
        let area = if pass == 0 {
            if slice == 0 {
                index - 1
            } else if same {
                slice as usize * segment + index - 1
            } else {
                slice as usize * segment - usize::from(index == 0)
            }
        } else if same {
            lane_length - segment + index - 1
        } else {
            lane_length - segment - usize::from(index == 0)
        } as u64;
        let mut relative = random & 0xffff_ffff;
        relative = (relative * relative) >> 32;
        let relative = area - 1 - ((area * relative) >> 32);
        let start_position = if pass != 0 && slice != SLICES - 1 { (slice as usize + 1) * segment } else { 0 };
        let reference = reference_lane * lane_length + (start_position + relative as usize) % lane_length;
        unsafe {
            let (previous_block, reference_block) = (&*memory.add(previous), &*memory.add(reference));
            fill(previous_block, reference_block, &mut *memory.add(current), pass != 0);
        }
        current += 1;
        previous += 1;
    }
}
