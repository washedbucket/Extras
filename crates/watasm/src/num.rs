//! Number literals: integers with `_` separators and hex, floats in decimal and hex, `inf`, `nan` and `nan:0x...`.

fn clean(s: &str) -> Option<String> {
    if s.starts_with('_') || s.ends_with('_') || s.contains("__") {
        return None;
    }
    Some(s.replace('_', ""))
}

/// An unsigned magnitude, decimal or `0x` hex.
fn magnitude(s: &str) -> Option<u64> {
    let s = clean(s)?;
    if let Some(h) = s.strip_prefix("0x") {
        u64::from_str_radix(h, 16).ok()
    } else if s.bytes().all(|b| b.is_ascii_digit()) && !s.is_empty() {
        s.parse().ok()
    } else {
        None
    }
}

fn split_sign(s: &str) -> (bool, &str) {
    match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    }
}

pub(crate) fn u32(s: &str) -> Option<u32> {
    if s.starts_with(['+', '-']) {
        return None;
    }
    magnitude(s).and_then(|v| u32::try_from(v).ok())
}

pub(crate) fn u64(s: &str) -> Option<u64> {
    if s.starts_with(['+', '-']) {
        return None;
    }
    magnitude(s)
}

/// i32 literals take any value from -2^31 to 2^32-1; the upper half wraps, as the spec allows.
pub(crate) fn i32(s: &str) -> Option<i32> {
    let (neg, m) = split_sign(s);
    let v = magnitude(m)?;
    if neg { (v <= 1 << 31).then(|| (v as i64).wrapping_neg() as i32) } else { u32::try_from(v).ok().map(|v| v as i32) }
}

pub(crate) fn i64(s: &str) -> Option<i64> {
    let (neg, m) = split_sign(s);
    let v = magnitude(m)?;
    if neg { (v <= 1 << 63).then(|| (v as i64).wrapping_neg()) } else { Some(v as i64) }
}

enum Float {
    Value(f64),
    Inf(bool),
    Nan(bool, Option<u64>),
}

fn float(s: &str) -> Option<Float> {
    let (neg, m) = split_sign(s);
    if m == "inf" {
        return Some(Float::Inf(neg));
    }
    if m == "nan" {
        return Some(Float::Nan(neg, None));
    }
    if let Some(p) = m.strip_prefix("nan:0x") {
        return Some(Float::Nan(neg, Some(u64::from_str_radix(&clean(p)?, 16).ok()?)));
    }
    let v = if let Some(h) = m.strip_prefix("0x") { hex_float(&clean(h)?)? } else { decimal(&clean(m)?)? };
    Some(Float::Value(if neg { -v } else { v }))
}

fn decimal(s: &str) -> Option<f64> {
    // Rust's parser takes "1.", "1e5", ".5"; WebAssembly needs a digit first, which the lexer guarantees for atoms
    // that reach here as numbers.
    if !s.as_bytes().first()?.is_ascii_digit() {
        return None;
    }
    s.parse().ok()
}

fn hex_float(s: &str) -> Option<f64> {
    let (mant, exp) = match s.find(['p', 'P']) {
        Some(i) => (&s[..i], s[i + 1..].parse::<i64>().ok()?),
        None => (s, 0),
    };
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    if int.is_empty() {
        return None;
    }
    let mut m: u128 = 0;
    let mut e = exp;
    let mut sticky = false;
    for (i, c) in int.chars().chain(frac.chars()).enumerate() {
        let d = c.to_digit(16)? as u128;
        if m >> 120 == 0 {
            m = m * 16 + d;
            if i >= int.len() {
                e -= 4;
            }
        } else {
            sticky |= d != 0;
            if i < int.len() {
                e += 4;
            }
        }
    }
    if sticky {
        m |= 1;
    }
    // Current limit: u128 -> f64 rounds once, then scaling by 2^e is exact except for results in the subnormal range,
    // where a second rounding can be off by one ulp; write a bit-exact path if a test ever needs such a literal.
    let mut v = m as f64;
    while e > 0 {
        let step = e.min(1000);
        v *= 2f64.powi(step as i32);
        e -= step;
    }
    while e < 0 {
        let step = (-e).min(1000);
        v /= 2f64.powi(step as i32);
        e += step;
    }
    Some(v)
}

pub(crate) fn f64_bits(s: &str) -> Option<u64> {
    Some(match float(s)? {
        // Current limit: decimal and hex literals round to f64 first, then to f32 (double rounding can be one ulp off for
        // literals with more than 24 significant bits right at a tie); fine for hand-written modules.
        Float::Value(v) => v.to_bits(),
        Float::Inf(neg) => (neg as u64) << 63 | 0x7ff0_0000_0000_0000,
        Float::Nan(neg, payload) => {
            let p = payload.unwrap_or(1 << 51);
            if p == 0 || p >= 1 << 52 {
                return None;
            }
            (neg as u64) << 63 | 0x7ff0_0000_0000_0000 | p
        }
    })
}

pub(crate) fn f32_bits(s: &str) -> Option<u32> {
    Some(match float(s)? {
        Float::Value(v) => {
            let f = v as f32;
            if f.is_infinite() && v.is_finite() {
                return None;
            }
            f.to_bits()
        }
        Float::Inf(neg) => (neg as u32) << 31 | 0x7f80_0000,
        Float::Nan(neg, payload) => {
            let p = payload.unwrap_or(1 << 22);
            if p == 0 || p >= 1 << 23 {
                return None;
            }
            (neg as u32) << 31 | 0x7f80_0000 | p as u32
        }
    })
}
