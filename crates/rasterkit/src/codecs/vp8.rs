//! VP8 key frames, WebP's lossy format (RFC 6386): the boolean decoder, frame header, segmentation, intra modes,
//! token decoding, dequantisation, inverse WHT and DCT, intra prediction and the normal and simple loop filters.
//! Output is planar YUV 4:2:0, cropped to the frame size.

use super::vp8_tables::{AC_QLOOKUP, COEFF_UPDATE_PROBS, DC_QLOOKUP, DEFAULT_COEFF_PROBS, KF_BMODE_PROBS};
use crate::{ImageError, ImageResult};

fn err(what: &str) -> ImageError {
    ImageError::decoding(format!("WebP lossy: {what}"))
}

struct Bool<'a> {
    data: &'a [u8],
    pos: usize,
    value: u32,
    range: u32,
    bits: i32,
}

impl<'a> Bool<'a> {
    fn new(data: &'a [u8]) -> Self {
        let mut b = Bool { data, pos: 0, value: 0, range: 255, bits: 0 };
        b.value = (b.byte() << 8) | b.byte();
        b
    }

    fn byte(&mut self) -> u32 {
        let v = self.data.get(self.pos).copied().unwrap_or(0) as u32;
        self.pos += 1;
        v
    }

    fn read(&mut self, prob: u8) -> bool {
        let split = 1 + (((self.range - 1) * prob as u32) >> 8);
        let big = split << 8;
        let bit = if self.value >= big {
            self.range -= split;
            self.value -= big;
            true
        } else {
            self.range = split;
            false
        };
        while self.range < 128 {
            self.value <<= 1;
            self.range <<= 1;
            self.bits += 1;
            if self.bits == 8 {
                self.bits = 0;
                self.value |= self.byte();
            }
        }
        bit
    }

    fn literal(&mut self, n: u32) -> u32 {
        (0..n).fold(0, |v, _| (v << 1) | self.read(128) as u32)
    }

    fn signed(&mut self, n: u32) -> i32 {
        let v = self.literal(n) as i32;
        if self.read(128) { -v } else { v }
    }

    fn flag_signed(&mut self, n: u32) -> i32 {
        if self.read(128) { self.signed(n) } else { 0 }
    }

    fn tree(&mut self, tree: &[i8], probs: &[u8]) -> u8 {
        let mut i = 0usize;
        loop {
            let next = tree[i + self.read(probs[i >> 1]) as usize];
            if next <= 0 {
                return (-next) as u8;
            }
            i = next as usize;
        }
    }
}

const DC_PRED: u8 = 0;
const V_PRED: u8 = 1;
const H_PRED: u8 = 2;
const TM_PRED: u8 = 3;
const B_PRED: u8 = 4;
const B_DC: u8 = 0;
const B_TM: u8 = 1;
const B_VE: u8 = 2;
const B_HE: u8 = 3;

const KF_YMODE_TREE: [i8; 8] =
    [-(B_PRED as i8), 2, 4, 6, -(DC_PRED as i8), -(V_PRED as i8), -(H_PRED as i8), -(TM_PRED as i8)];
const KF_YMODE_PROB: [u8; 4] = [145, 156, 163, 128];
const UV_MODE_TREE: [i8; 6] = [-(DC_PRED as i8), 2, -(V_PRED as i8), 4, -(H_PRED as i8), -(TM_PRED as i8)];
const KF_UV_MODE_PROB: [u8; 3] = [142, 114, 183];
/// B_DC, B_TM, B_VE, B_HE, B_LD, B_RD, B_VR, B_VL, B_HD, B_HU = 0..9
const BMODE_TREE: [i8; 18] = [0, 2, -1, 4, -2, 6, 8, 12, -3, 10, -5, -6, -4, 14, -7, 16, -8, -9];
const SEGMENT_TREE: [i8; 6] = [2, 4, 0, -1, -2, -3];
const COEFF_BANDS: [usize; 17] = [0, 1, 2, 3, 6, 4, 5, 6, 6, 6, 6, 6, 6, 6, 6, 7, 0];
const ZIGZAG: [usize; 16] = [0, 1, 4, 8, 5, 2, 3, 6, 9, 12, 13, 10, 7, 11, 14, 15];
const PCAT: [&[u8]; 6] = [
    &[159],
    &[165, 145],
    &[173, 148, 140],
    &[176, 155, 140, 135],
    &[180, 157, 141, 134, 130],
    &[254, 254, 243, 230, 196, 177, 153, 140, 133, 130, 129],
];
const CAT_BASE: [i32; 6] = [5, 7, 11, 19, 35, 67];

#[derive(Clone, Copy, Default)]
struct Quant {
    y1: [i32; 2],
    y2: [i32; 2],
    uv: [i32; 2],
}

#[derive(Clone, Default)]
struct MbInfo {
    ymode: u8,
    bmodes: [u8; 16],
    uvmode: u8,
    segment: usize,
    skip: bool,
    /// Whether any coefficient was coded (decides the inner-edge loop filtering).
    has_coeffs: bool,
}

/// Decoded planes: Y at full size, U and V at half size, each padded to whole macroblocks.
pub(crate) struct Yuv {
    pub width: usize,
    pub height: usize,
    pub y: Vec<u8>,
    pub u: Vec<u8>,
    pub v: Vec<u8>,
    pub y_stride: usize,
    pub uv_stride: usize,
}

pub(crate) fn dimensions(data: &[u8]) -> ImageResult<(usize, usize)> {
    if data.len() < 10 || data[3..6] != [0x9d, 0x01, 0x2a] {
        return Err(err("bad frame header"));
    }
    if data[0] & 1 != 0 {
        return Err(err("not a key frame"));
    }
    let w = (u16::from_le_bytes([data[6], data[7]]) & 0x3fff) as usize;
    let h = (u16::from_le_bytes([data[8], data[9]]) & 0x3fff) as usize;
    Ok((w, h))
}

pub(crate) fn decode(data: &[u8]) -> ImageResult<Yuv> {
    let (width, height) = dimensions(data)?;
    if width == 0 || height == 0 {
        return Err(err("empty frame"));
    }
    let tag = u32::from_le_bytes([data[0], data[1], data[2], 0]);
    let first_size = (tag >> 5) as usize;
    let first = data.get(10..10 + first_size).ok_or_else(|| err("first partition cut short"))?;
    let mut d = Bool::new(first);
    let _color_space = d.literal(1);
    let _clamping = d.literal(1);
    // Segmentation.
    let mut seg_enabled = false;
    let mut seg_update_map = false;
    let mut seg_abs = false;
    let mut seg_quant = [0i32; 4];
    let mut seg_lf = [0i32; 4];
    let mut seg_probs = [255u8; 3];
    if d.read(128) {
        seg_enabled = true;
        seg_update_map = d.read(128);
        let update_data = d.read(128);
        if update_data {
            seg_abs = d.read(128);
            for q in &mut seg_quant {
                *q = d.flag_signed(7);
            }
            for l in &mut seg_lf {
                *l = d.flag_signed(6);
            }
        }
        if seg_update_map {
            for p in &mut seg_probs {
                *p = if d.read(128) { d.literal(8) as u8 } else { 255 };
            }
        }
    }
    let simple_filter = d.read(128);
    let filter_level = d.literal(6) as i32;
    let sharpness = d.literal(3) as i32;
    let mut ref_lf_delta = [0i32; 4];
    let mut mode_lf_delta = [0i32; 4];
    if d.read(128) && d.read(128) {
        for v in &mut ref_lf_delta {
            if d.read(128) {
                *v = d.signed(6);
            }
        }
        for v in &mut mode_lf_delta {
            if d.read(128) {
                *v = d.signed(6);
            }
        }
    }
    let partitions = 1usize << d.literal(2);
    let y_ac = d.literal(7) as i32;
    let deltas: [i32; 5] = std::array::from_fn(|_| d.flag_signed(4));
    let [y_dc_d, y2_dc_d, y2_ac_d, uv_dc_d, uv_ac_d] = deltas;
    let _refresh_probs = d.literal(1);
    let mut probs = DEFAULT_COEFF_PROBS;
    for (i, p) in probs.iter_mut().enumerate() {
        if d.read(COEFF_UPDATE_PROBS[i]) {
            *p = d.literal(8) as u8;
        }
    }
    let skip_enabled = d.read(128);
    let skip_prob = if skip_enabled { d.literal(8) as u8 } else { 0 };
    // Quantisers per segment.
    let q = |i: i32| i.clamp(0, 127) as usize;
    let quants: Vec<Quant> = (0..4)
        .map(|s| {
            let base = if seg_enabled { if seg_abs { seg_quant[s] } else { y_ac + seg_quant[s] } } else { y_ac };
            let y2ac = (AC_QLOOKUP[q(base + y2_ac_d)] as i32 * 155 / 100).max(8);
            Quant {
                y1: [DC_QLOOKUP[q(base + y_dc_d)] as i32, AC_QLOOKUP[q(base)] as i32],
                y2: [DC_QLOOKUP[q(base + y2_dc_d)] as i32 * 2, y2ac],
                uv: [(DC_QLOOKUP[q(base + uv_dc_d)] as i32).min(132), AC_QLOOKUP[q(base + uv_ac_d)] as i32],
            }
        })
        .collect();
    // DCT partitions.
    let sizes_at = 10 + first_size;
    let mut part_data = Vec::with_capacity(partitions);
    let mut at = sizes_at + 3 * (partitions - 1);
    for p in 0..partitions {
        let size = if p + 1 < partitions {
            let s = data.get(sizes_at + 3 * p..sizes_at + 3 * p + 3).ok_or_else(|| err("partition sizes cut short"))?;
            u32::from_le_bytes([s[0], s[1], s[2], 0]) as usize
        } else {
            data.len().saturating_sub(at)
        };
        let end = (at + size).min(data.len());
        part_data.push(data.get(at.min(data.len())..end).unwrap_or(&[]));
        at = end;
    }
    let mut parts: Vec<Bool<'_>> = part_data.into_iter().map(Bool::new).collect();

    let mbw = width.div_ceil(16);
    let mbh = height.div_ceil(16);
    let y_stride = mbw * 16;
    let uv_stride = mbw * 8;
    let mut out = Yuv {
        width,
        height,
        y: vec![0; y_stride * mbh * 16],
        u: vec![0; uv_stride * mbh * 8],
        v: vec![0; uv_stride * mbh * 8],
        y_stride,
        uv_stride,
    };
    let mut infos = vec![MbInfo::default(); mbw * mbh];
    // Non-zero contexts: per 4x4 column above (4 luma + 2 + 2 chroma + y2) and for the left of the current MB.
    let mut nz_above = vec![[0u8; 9]; mbw];
    let mut above_bmodes = vec![[B_DC; 4]; mbw];
    for my in 0..mbh {
        let mut nz_left = [0u8; 9];
        let mut left_bmodes = [B_DC; 4];
        let part = &mut parts[my % partitions];
        for mx in 0..mbw {
            let mut info = MbInfo::default();
            if seg_update_map {
                info.segment = d.tree(&SEGMENT_TREE, &seg_probs) as usize;
            }
            info.skip = skip_enabled && d.read(skip_prob);
            info.ymode = d.tree(&KF_YMODE_TREE, &KF_YMODE_PROB);
            if info.ymode == B_PRED {
                for i in 0..16 {
                    let a = if i < 4 { above_bmodes[mx][i] } else { info.bmodes[i - 4] };
                    let l = if i % 4 == 0 { left_bmodes[i / 4] } else { info.bmodes[i - 1] };
                    let p = &KF_BMODE_PROBS[(a as usize * 10 + l as usize) * 9..][..9];
                    info.bmodes[i] = d.tree(&BMODE_TREE, p);
                }
            } else {
                let implied = match info.ymode {
                    V_PRED => B_VE,
                    H_PRED => B_HE,
                    TM_PRED => B_TM,
                    _ => B_DC,
                };
                info.bmodes = [implied; 16];
            }
            for i in 0..4 {
                above_bmodes[mx][i] = info.bmodes[12 + i];
                left_bmodes[i] = info.bmodes[i * 4 + 3];
            }
            info.uvmode = d.tree(&UV_MODE_TREE, &KF_UV_MODE_PROB);

            // Residuals.
            let mut coeffs = [[0i32; 16]; 25];
            let has_y2 = info.ymode != B_PRED;
            if !info.skip {
                let quant = quants[info.segment];
                let mut any = false;
                let first = if has_y2 {
                    let ctx = (nz_above[mx][8] + nz_left[8]) as usize;
                    let nz = tokens(part, &probs, 1, 0, ctx, quant.y2, &mut coeffs[24]);
                    nz_above[mx][8] = nz as u8;
                    nz_left[8] = nz as u8;
                    any |= nz;
                    1
                } else {
                    0
                };
                let ytype = if has_y2 { 0 } else { 3 };
                for by in 0..4 {
                    for bx in 0..4 {
                        let ctx = (nz_above[mx][bx] + nz_left[by]) as usize;
                        let nz = tokens(part, &probs, ytype, first, ctx, quant.y1, &mut coeffs[by * 4 + bx]);
                        nz_above[mx][bx] = nz as u8;
                        nz_left[by] = nz as u8;
                        any |= nz;
                    }
                }
                for (plane, base) in [(0usize, 16usize), (1, 20)] {
                    for by in 0..2 {
                        for bx in 0..2 {
                            let (ai, li) = (4 + plane * 2 + bx, 4 + plane * 2 + by);
                            let ctx = (nz_above[mx][ai] + nz_left[li]) as usize;
                            let nz = tokens(part, &probs, 2, 0, ctx, quant.uv, &mut coeffs[base + by * 2 + bx]);
                            nz_above[mx][ai] = nz as u8;
                            nz_left[li] = nz as u8;
                            any |= nz;
                        }
                    }
                }
                info.has_coeffs = any;
            } else {
                // A skipped macroblock clears its contexts, keeping the Y2 one when it has no Y2 block.
                for i in 0..8 {
                    nz_above[mx][i] = 0;
                    nz_left[i] = 0;
                }
                if has_y2 {
                    nz_above[mx][8] = 0;
                    nz_left[8] = 0;
                }
            }
            if has_y2 && !info.skip {
                let dc = iwht(&coeffs[24]);
                for (i, v) in dc.iter().enumerate() {
                    coeffs[i][0] = *v;
                }
            }
            reconstruct(&mut out, mx, my, &info, &coeffs, mbw);
            infos[my * mbw + mx] = info;
        }
    }
    if filter_level > 0 {
        loop_filter(
            &mut out,
            &infos,
            mbw,
            mbh,
            filter_level,
            sharpness,
            simple_filter,
            seg_enabled,
            seg_abs,
            &seg_lf,
            &ref_lf_delta,
            &mode_lf_delta,
        );
    }
    Ok(out)
}

/// Reads one block's tokens into dequantised coefficients (natural order). Returns whether any token was coded.
fn tokens(
    d: &mut Bool<'_>,
    probs: &[u8; 1056],
    kind: usize,
    first: usize,
    ctx: usize,
    q: [i32; 2],
    out: &mut [i32; 16],
) -> bool {
    let p = |band: usize, ctx: usize| ((kind * 8 + band) * 3 + ctx) * 11;
    let mut i = first;
    let mut at = p(COEFF_BANDS[i], ctx);
    if !d.read(probs[at]) {
        return false;
    }
    loop {
        // Zero tokens (an end of block cannot follow a zero).
        while !d.read(probs[at + 1]) {
            i += 1;
            if i == 16 {
                return true;
            }
            at = p(COEFF_BANDS[i], 0);
        }
        let (v, next_ctx) = if !d.read(probs[at + 2]) {
            (1, 1)
        } else {
            let v = if !d.read(probs[at + 3]) {
                if !d.read(probs[at + 4]) { 2 } else { 3 + d.read(probs[at + 5]) as i32 }
            } else if !d.read(probs[at + 6]) {
                if !d.read(probs[at + 7]) {
                    5 + d.read(159) as i32
                } else {
                    7 + 2 * d.read(165) as i32 + d.read(145) as i32
                }
            } else {
                let b1 = d.read(probs[at + 8]) as usize;
                let b0 = d.read(probs[at + 9 + b1]) as usize;
                let cat = 2 + 2 * b1 + b0;
                CAT_BASE[cat] + PCAT[cat].iter().fold(0, |acc, &pr| (acc << 1) | d.read(pr) as i32)
            };
            (v, 2)
        };
        let signed = if d.read(128) { -v } else { v };
        out[ZIGZAG[i]] = signed * if i == 0 { q[0] } else { q[1] };
        i += 1;
        if i == 16 {
            return true;
        }
        at = p(COEFF_BANDS[i], next_ctx);
        if !d.read(probs[at]) {
            return true;
        }
    }
}

fn iwht(input: &[i32; 16]) -> [i32; 16] {
    let mut t = [0i32; 16];
    for i in 0..4 {
        let a1 = input[i] + input[12 + i];
        let b1 = input[4 + i] + input[8 + i];
        let c1 = input[4 + i] - input[8 + i];
        let d1 = input[i] - input[12 + i];
        t[i] = a1 + b1;
        t[4 + i] = c1 + d1;
        t[8 + i] = a1 - b1;
        t[12 + i] = d1 - c1;
    }
    let mut out = [0i32; 16];
    for r in 0..4 {
        let ip = &t[r * 4..r * 4 + 4];
        let a1 = ip[0] + ip[3];
        let b1 = ip[1] + ip[2];
        let c1 = ip[1] - ip[2];
        let d1 = ip[0] - ip[3];
        out[r * 4] = (a1 + b1 + 3) >> 3;
        out[r * 4 + 1] = (c1 + d1 + 3) >> 3;
        out[r * 4 + 2] = (a1 - b1 + 3) >> 3;
        out[r * 4 + 3] = (d1 - c1 + 3) >> 3;
    }
    out
}

/// Inverse DCT of one block, added to the prediction already in `dst`.
fn idct_add(c: &[i32; 16], dst: &mut [u8], at: usize, stride: usize) {
    const C1: i32 = 20091;
    const S1: i32 = 35468;
    let mut t = [0i32; 16];
    for i in 0..4 {
        let a1 = c[i] + c[8 + i];
        let b1 = c[i] - c[8 + i];
        let c1 = ((c[4 + i] * S1) >> 16) - (c[12 + i] + ((c[12 + i] * C1) >> 16));
        let d1 = (c[4 + i] + ((c[4 + i] * C1) >> 16)) + ((c[12 + i] * S1) >> 16);
        t[i] = a1 + d1;
        t[12 + i] = a1 - d1;
        t[4 + i] = b1 + c1;
        t[8 + i] = b1 - c1;
    }
    for r in 0..4 {
        let ip = &t[r * 4..r * 4 + 4];
        let a1 = ip[0] + ip[2];
        let b1 = ip[0] - ip[2];
        let c1 = ((ip[1] * S1) >> 16) - (ip[3] + ((ip[3] * C1) >> 16));
        let d1 = (ip[1] + ((ip[1] * C1) >> 16)) + ((ip[3] * S1) >> 16);
        let row = [(a1 + d1 + 4) >> 3, (b1 + c1 + 4) >> 3, (b1 - c1 + 4) >> 3, (a1 - d1 + 4) >> 3];
        for (x, v) in row.iter().enumerate() {
            let p = &mut dst[at + r * stride + x];
            *p = (*p as i32 + v).clamp(0, 255) as u8;
        }
    }
}

/// Edge pixels for prediction: the row above (with 4 beyond for the above-right), the column to the left and the
/// corner, with the frame-edge values VP8 uses (127 above the frame, 129 left of it).
fn edges(
    plane: &[u8],
    stride: usize,
    x0: usize,
    y0: usize,
    size: usize,
    extra: usize,
    frame_w: usize,
) -> (Vec<u8>, Vec<u8>, u8) {
    let above: Vec<u8> = (0..size + extra)
        .map(|i| {
            if y0 == 0 {
                127
            } else {
                let x = x0 + i;
                // Past the right edge of the frame the last pixel of the row above repeats.
                let x = if x >= frame_w { x0 + size - 1 } else { x };
                plane[(y0 - 1) * stride + x]
            }
        })
        .collect();
    let left: Vec<u8> = (0..size).map(|i| if x0 == 0 { 129 } else { plane[(y0 + i) * stride + x0 - 1] }).collect();
    let corner = if y0 == 0 {
        127
    } else if x0 == 0 {
        129
    } else {
        plane[(y0 - 1) * stride + x0 - 1]
    };
    (above, left, corner)
}

fn predict_block(plane: &mut [u8], stride: usize, x0: usize, y0: usize, size: usize, mode: u8) {
    let (above, left, corner) = edges(plane, stride, x0, y0, size, 0, usize::MAX);
    let shift = if size == 16 { 4 } else { 3 };
    for y in 0..size {
        for x in 0..size {
            let v = match mode {
                V_PRED => above[x],
                H_PRED => left[y],
                TM_PRED => (left[y] as i32 + above[x] as i32 - corner as i32).clamp(0, 255) as u8,
                _ => {
                    let (has_a, has_l) = (y0 > 0, x0 > 0);
                    let sa: u32 = above.iter().map(|&v| v as u32).sum();
                    let sl: u32 = left.iter().map(|&v| v as u32).sum();
                    match (has_a, has_l) {
                        (true, true) => ((sa + sl + size as u32) >> (shift + 1)) as u8,
                        (true, false) => ((sa + (size as u32 >> 1)) >> shift) as u8,
                        (false, true) => ((sl + (size as u32 >> 1)) >> shift) as u8,
                        _ => 128,
                    }
                }
            };
            plane[(y0 + y) * stride + x0 + x] = v;
        }
    }
}

fn avg2(a: u8, b: u8) -> u8 {
    ((a as u16 + b as u16 + 1) >> 1) as u8
}

fn avg3(a: u8, b: u8, c: u8) -> u8 {
    ((a as u16 + 2 * b as u16 + c as u16 + 2) >> 2) as u8
}

/// One 4x4 luma sub-block prediction. `a` holds 8 pixels above (4 above-right), `l` 4 to the left, `p` the corner.
fn predict_sub(mode: u8, a: &[u8; 8], l: &[u8; 4], p: u8) -> [[u8; 4]; 4] {
    let mut b = [[0u8; 4]; 4];
    let e = [l[3], l[2], l[1], l[0], p, a[0], a[1], a[2], a[3]];
    match mode {
        0 => {
            let s: u16 = a[..4].iter().chain(l.iter()).map(|&v| v as u16).sum();
            b = [[((s + 4) >> 3) as u8; 4]; 4];
        }
        1 => {
            for (r, row) in b.iter_mut().enumerate() {
                for (c, v) in row.iter_mut().enumerate() {
                    *v = (l[r] as i32 + a[c] as i32 - p as i32).clamp(0, 255) as u8;
                }
            }
        }
        2 => {
            let row = [avg3(p, a[0], a[1]), avg3(a[0], a[1], a[2]), avg3(a[1], a[2], a[3]), avg3(a[2], a[3], a[4])];
            b = [row; 4];
        }
        3 => {
            let col = [avg3(p, l[0], l[1]), avg3(l[0], l[1], l[2]), avg3(l[1], l[2], l[3]), avg3(l[2], l[3], l[3])];
            for r in 0..4 {
                b[r] = [col[r]; 4];
            }
        }
        4 => {
            // LD
            let v = |k: usize| if k + 2 < 8 { avg3(a[k], a[k + 1], a[k + 2]) } else { avg3(a[6], a[7], a[7]) };
            // RD
            #[allow(clippy::needless_range_loop)]
            for r in 0..4 {
                #[allow(clippy::needless_range_loop)]
                for c in 0..4 {
                    b[r][c] = v(r + c);
                }
            }
        }
        5 =>
        {
            #[allow(clippy::needless_range_loop)]
            for r in 0..4 {
                #[allow(clippy::needless_range_loop)]
                for c in 0..4 {
                    let k = 3 - r + c;
                    b[r][c] = avg3(e[k], e[k + 1], e[k + 2]);
                }
            }
        }
        6 => {
            // VR
            b[3][0] = avg3(e[1], e[2], e[3]);
            b[2][0] = avg3(e[2], e[3], e[4]);
            b[3][1] = avg3(e[3], e[4], e[5]);
            b[1][0] = b[3][1];
            b[2][1] = avg2(e[4], e[5]);
            b[0][0] = b[2][1];
            b[3][2] = avg3(e[4], e[5], e[6]);
            b[1][1] = b[3][2];
            b[2][2] = avg2(e[5], e[6]);
            b[0][1] = b[2][2];
            b[3][3] = avg3(e[5], e[6], e[7]);
            b[1][2] = b[3][3];
            b[2][3] = avg2(e[6], e[7]);
            b[0][2] = b[2][3];
            b[1][3] = avg3(e[6], e[7], e[8]);
            b[0][3] = avg2(e[7], e[8]);
        }
        7 => {
            // VL
            b[0][0] = avg2(a[0], a[1]);
            b[1][0] = avg3(a[0], a[1], a[2]);
            b[2][0] = avg2(a[1], a[2]);
            b[0][1] = b[2][0];
            b[1][1] = avg3(a[1], a[2], a[3]);
            b[3][0] = b[1][1];
            b[2][1] = avg2(a[2], a[3]);
            b[0][2] = b[2][1];
            b[3][1] = avg3(a[2], a[3], a[4]);
            b[1][2] = b[3][1];
            b[2][2] = avg2(a[3], a[4]);
            b[0][3] = b[2][2];
            b[3][2] = avg3(a[3], a[4], a[5]);
            b[1][3] = b[3][2];
            b[2][3] = avg3(a[4], a[5], a[6]);
            b[3][3] = avg3(a[5], a[6], a[7]);
        }
        8 => {
            // HD
            b[3][0] = avg2(e[0], e[1]);
            b[3][1] = avg3(e[0], e[1], e[2]);
            b[2][0] = avg2(e[1], e[2]);
            b[3][2] = b[2][0];
            b[2][1] = avg3(e[1], e[2], e[3]);
            b[3][3] = b[2][1];
            b[2][2] = avg2(e[2], e[3]);
            b[1][0] = b[2][2];
            b[2][3] = avg3(e[2], e[3], e[4]);
            b[1][1] = b[2][3];
            b[1][2] = avg2(e[3], e[4]);
            b[0][0] = b[1][2];
            b[1][3] = avg3(e[3], e[4], e[5]);
            b[0][1] = b[1][3];
            b[0][2] = avg3(e[4], e[5], e[6]);
            b[0][3] = avg3(e[5], e[6], e[7]);
        }
        _ => {
            // HU
            b[0][0] = avg2(l[0], l[1]);
            b[0][1] = avg3(l[0], l[1], l[2]);
            b[0][2] = avg2(l[1], l[2]);
            b[1][0] = b[0][2];
            b[0][3] = avg3(l[1], l[2], l[3]);
            b[1][1] = b[0][3];
            b[1][2] = avg2(l[2], l[3]);
            b[2][0] = b[1][2];
            b[1][3] = avg3(l[2], l[3], l[3]);
            b[2][1] = b[1][3];
            b[2][2] = l[3];
            b[2][3] = l[3];
            b[3] = [l[3]; 4];
        }
    }
    b
}

fn reconstruct(out: &mut Yuv, mx: usize, my: usize, info: &MbInfo, coeffs: &[[i32; 16]; 25], mbw: usize) {
    let (ys, uvs) = (out.y_stride, out.uv_stride);
    let (x0, y0) = (mx * 16, my * 16);
    if info.ymode == B_PRED {
        // The above-right of the macroblock serves the right column of sub-blocks in every row.
        let mut above_right = [127u8; 4];
        if my > 0 {
            for (i, v) in above_right.iter_mut().enumerate() {
                let x = if mx + 1 < mbw { x0 + 16 + i } else { x0 + 15 };
                *v = out.y[(y0 - 1) * ys + x];
            }
        }
        #[allow(clippy::needless_range_loop)]
        for sb in 0..16 {
            let (sx, sy) = (x0 + (sb % 4) * 4, y0 + (sb / 4) * 4);
            let mut a = [0u8; 8];
            for (i, v) in a.iter_mut().enumerate() {
                *v = if i >= 4 && sb % 4 == 3 {
                    above_right[i - 4]
                } else if i >= 4 && sb >= 4 {
                    out.y[(sy - 1) * ys + sx + i]
                } else if sy == 0 {
                    127
                } else {
                    out.y[(sy - 1) * ys + sx + i]
                };
            }
            if sb < 4 && sb % 4 != 3 && my > 0 {
                #[allow(clippy::needless_range_loop)]
                for i in 4..8 {
                    a[i] = out.y[(sy - 1) * ys + sx + i];
                }
            }
            let l: [u8; 4] = std::array::from_fn(|i| if sx == 0 { 129 } else { out.y[(sy + i) * ys + sx - 1] });
            let p = if sy == 0 {
                127
            } else if sx == 0 {
                129
            } else {
                out.y[(sy - 1) * ys + sx - 1]
            };
            let pred = predict_sub(info.bmodes[sb], &a, &l, p);
            #[allow(clippy::needless_range_loop)]
            for r in 0..4 {
                out.y[(sy + r) * ys + sx..(sy + r) * ys + sx + 4].copy_from_slice(&pred[r]);
            }
            idct_add(&coeffs[sb], &mut out.y, sy * ys + sx, ys);
        }
    } else {
        predict_block(&mut out.y, ys, x0, y0, 16, info.ymode);
        #[allow(clippy::needless_range_loop)]
        for sb in 0..16 {
            idct_add(&coeffs[sb], &mut out.y, (y0 + (sb / 4) * 4) * ys + x0 + (sb % 4) * 4, ys);
        }
    }
    let (cx, cy) = (mx * 8, my * 8);
    for (plane, base) in [(&mut out.u, 16usize), (&mut out.v, 20usize)] {
        predict_block(plane, uvs, cx, cy, 8, info.uvmode);
        for sb in 0..4 {
            idct_add(&coeffs[base + sb], plane, (cy + (sb / 2) * 4) * uvs + cx + (sb % 2) * 4, uvs);
        }
    }
}

fn s(v: u8) -> i32 {
    v as i32 - 128
}

fn c(v: i32) -> i32 {
    v.clamp(-128, 127)
}

fn u(v: i32) -> u8 {
    (c(v) + 128) as u8
}

#[allow(clippy::too_many_arguments)]
/// The pixels across an edge: p3 p2 p1 p0 | q0 q1 q2 q3, at `at` with `step` between them.
fn filter_edge(
    px: &mut [u8],
    at: usize,
    step: usize,
    edge: i32,
    interior: i32,
    hev_t: i32,
    mb_edge: bool,
    simple: bool,
) {
    let get = |k: isize| px[(at as isize + k * step as isize) as usize];
    let (p3, p2, p1, p0, q0, q1, q2, q3) = (get(-4), get(-3), get(-2), get(-1), get(0), get(1), get(2), get(3));
    let ad = |a: u8, b: u8| (a as i32 - b as i32).abs();
    if ad(p0, q0) * 2 + ad(p1, q1) / 2 > edge {
        return;
    }
    let set = |px: &mut [u8], k: isize, v: u8| px[(at as isize + k * step as isize) as usize] = v;
    let common = |px: &mut [u8], outer: bool| -> i32 {
        let a = c(if outer { c(s(p1) - s(q1)) } else { 0 } + 3 * (s(q0) - s(p0)));
        let f = c(a + 4) >> 3;
        let e = c(a + 3) >> 3;
        set(px, 0, u(s(q0) - f));
        set(px, -1, u(s(p0) + e));
        a
    };
    if simple {
        common(px, true);
        return;
    }
    if ad(p3, p2) > interior
        || ad(p2, p1) > interior
        || ad(p1, p0) > interior
        || ad(q1, q0) > interior
        || ad(q2, q1) > interior
        || ad(q3, q2) > interior
    {
        return;
    }
    let hev = ad(p1, p0) > hev_t || ad(q1, q0) > hev_t;
    if mb_edge {
        if hev {
            common(px, true);
        } else {
            let w = c(c(s(p1) - s(q1)) + 3 * (s(q0) - s(p0)));
            let a = c((27 * w + 63) >> 7);
            set(px, 0, u(s(q0) - a));
            set(px, -1, u(s(p0) + a));
            let a = c((18 * w + 63) >> 7);
            set(px, 1, u(s(q1) - a));
            set(px, -2, u(s(p1) + a));
            let a = c((9 * w + 63) >> 7);
            set(px, 2, u(s(q2) - a));
            set(px, -3, u(s(p2) + a));
        }
    } else {
        let a = (common(px, hev) + 1) >> 1;
        if !hev {
            set(px, 1, u(s(q1) - a));
            set(px, -2, u(s(p1) + a));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn loop_filter(
    out: &mut Yuv,
    infos: &[MbInfo],
    mbw: usize,
    mbh: usize,
    level: i32,
    sharpness: i32,
    simple: bool,
    seg_enabled: bool,
    seg_abs: bool,
    seg_lf: &[i32; 4],
    ref_delta: &[i32; 4],
    mode_delta: &[i32; 4],
) {
    let (ys, uvs) = (out.y_stride, out.uv_stride);
    for my in 0..mbh {
        for mx in 0..mbw {
            let info = &infos[my * mbw + mx];
            let mut lvl = if seg_enabled {
                if seg_abs { seg_lf[info.segment] } else { level + seg_lf[info.segment] }
            } else {
                level
            };
            lvl += ref_delta[0];
            if info.ymode == B_PRED {
                lvl += mode_delta[0];
            }
            let lvl = lvl.clamp(0, 63);
            if lvl == 0 {
                continue;
            }
            let mut interior = lvl;
            if sharpness > 0 {
                interior >>= if sharpness > 4 { 2 } else { 1 };
                interior = interior.min(9 - sharpness);
            }
            let interior = interior.max(1);
            let hev_t = if lvl >= 40 {
                2
            } else if lvl >= 15 {
                1
            } else {
                0
            };
            let mb_limit = (lvl + 2) * 2 + interior;
            let sub_limit = lvl * 2 + interior;
            let inner = info.ymode == B_PRED || info.has_coeffs;
            let (x0, y0) = (mx * 16, my * 16);
            let (cx, cy) = (mx * 8, my * 8);
            if mx > 0 {
                for i in 0..16 {
                    filter_edge(&mut out.y, (y0 + i) * ys + x0, 1, mb_limit, interior, hev_t, true, simple);
                }
                if !simple {
                    for i in 0..8 {
                        filter_edge(&mut out.u, (cy + i) * uvs + cx, 1, mb_limit, interior, hev_t, true, false);
                        filter_edge(&mut out.v, (cy + i) * uvs + cx, 1, mb_limit, interior, hev_t, true, false);
                    }
                }
            }
            if inner {
                for e in [4, 8, 12] {
                    for i in 0..16 {
                        filter_edge(&mut out.y, (y0 + i) * ys + x0 + e, 1, sub_limit, interior, hev_t, false, simple);
                    }
                }
                if !simple {
                    for i in 0..8 {
                        filter_edge(&mut out.u, (cy + i) * uvs + cx + 4, 1, sub_limit, interior, hev_t, false, false);
                        filter_edge(&mut out.v, (cy + i) * uvs + cx + 4, 1, sub_limit, interior, hev_t, false, false);
                    }
                }
            }
            if my > 0 {
                for i in 0..16 {
                    filter_edge(&mut out.y, y0 * ys + x0 + i, ys, mb_limit, interior, hev_t, true, simple);
                }
                if !simple {
                    for i in 0..8 {
                        filter_edge(&mut out.u, cy * uvs + cx + i, uvs, mb_limit, interior, hev_t, true, false);
                        filter_edge(&mut out.v, cy * uvs + cx + i, uvs, mb_limit, interior, hev_t, true, false);
                    }
                }
            }
            if inner {
                for e in [4, 8, 12] {
                    for i in 0..16 {
                        filter_edge(&mut out.y, (y0 + e) * ys + x0 + i, ys, sub_limit, interior, hev_t, false, simple);
                    }
                }
                if !simple {
                    for i in 0..8 {
                        filter_edge(&mut out.u, (cy + 4) * uvs + cx + i, uvs, sub_limit, interior, hev_t, false, false);
                        filter_edge(&mut out.v, (cy + 4) * uvs + cx + i, uvs, sub_limit, interior, hev_t, false, false);
                    }
                }
            }
        }
    }
}

/// RGB from the decoded planes with bilinear chroma upsampling (what libwebp calls fancy upsampling), in integers:
/// the four chroma samples around a luma pixel are weighted 9:3:3:1.
pub(crate) fn to_rgb(yuv: &Yuv) -> Vec<u8> {
    let (w, h) = (yuv.width, yuv.height);
    let mut rgb = vec![0u8; w * h * 3];
    if rgb.is_empty() {
        return rgb;
    }
    let threads = if cfg!(target_family = "wasm") || w * h < 1 << 17 {
        1
    } else {
        std::thread::available_parallelism().map_or(1, |n| n.get())
    };
    if threads == 1 {
        rows_to_rgb(yuv, 0, &mut rgb);
        return rgb;
    }
    let band = h.div_ceil(threads);
    std::thread::scope(|scope| {
        for (n, out) in rgb.chunks_mut(band * w * 3).enumerate() {
            scope.spawn(move || rows_to_rgb(yuv, n * band, out));
        }
    });
    rgb
}

/// Converts the rows from `first` that fill `out`.
fn rows_to_rgb(yuv: &Yuv, first: usize, out: &mut [u8]) {
    let w = yuv.width;
    let (cw, ch) = (w.div_ceil(2), yuv.height.div_ceil(2));
    // The sample a position leans on most, and its neighbour on the other side.
    let pair = |at: usize, count: usize| {
        let near = at / 2;
        let far = if at % 2 == 1 { (near + 1).min(count - 1) } else { near.saturating_sub(1) };
        (near, far)
    };
    let (mut u, mut v) = (vec![0i32; cw], vec![0i32; cw]);
    for (row, line) in out.chunks_exact_mut(w * 3).enumerate() {
        let y = first + row;
        let (near, far) = pair(y, ch);
        for (mixed, plane) in [(&mut u, &yuv.u), (&mut v, &yuv.v)] {
            let a = &plane[near * yuv.uv_stride..][..cw];
            let b = &plane[far * yuv.uv_stride..][..cw];
            for ((m, &a), &b) in mixed.iter_mut().zip(a).zip(b) {
                *m = 3 * i32::from(a) + i32::from(b);
            }
        }
        let luma = &yuv.y[y * yuv.y_stride..][..w];
        for (x, (pixel, &l)) in line.chunks_exact_mut(3).zip(luma).enumerate() {
            let (near, far) = pair(x, cw);
            // Sixteen times the chroma, centred; the factors below are thousandths.
            let cb = 3 * u[near] + u[far] - 2048;
            let cr = 3 * v[near] + v[far] - 2048;
            let grey = 1164 * 16 * (i32::from(l) - 16) + 8000;
            let cl = |value: i32| (value.max(0) / 16000).min(255) as u8;
            pixel[0] = cl(grey + 1596 * cr);
            pixel[1] = cl(grey - 813 * cr - 391 * cb);
            pixel[2] = cl(grey + 2018 * cb);
        }
    }
}
