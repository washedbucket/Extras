//! Internationalized domain names: Punycode (RFC 3492) and a small UTS #46 mapping, enough to turn `bücher.de`
//! into `xn--bcher-kva.de` and back.

use crate::normalize::{casefold, is_mark, nfc, nfkc};

const BASE: u32 = 36;
const T_MIN: u32 = 1;
const T_MAX: u32 = 26;
const SKEW: u32 = 38;
const DAMP: u32 = 700;
const INITIAL_BIAS: u32 = 72;
const INITIAL_N: u32 = 128;

fn adapt(mut delta: u32, num_points: u32, first: bool) -> u32 {
    delta /= if first { DAMP } else { 2 };
    delta += delta / num_points;
    let mut k = 0;
    while delta > ((BASE - T_MIN) * T_MAX) / 2 {
        delta /= BASE - T_MIN;
        k += BASE;
    }
    k + (BASE - T_MIN + 1) * delta / (delta + SKEW)
}

fn digit(d: u32) -> char {
    (if d < 26 { b'a' + d as u8 } else { b'0' + (d - 26) as u8 }) as char
}

/// Encodes one label's code points as Punycode, without the `xn--` prefix.
pub(crate) fn punycode_encode(input: &[char]) -> Option<String> {
    let mut out: String = input.iter().filter(|c| c.is_ascii()).collect();
    let basic = out.len() as u32;
    if basic > 0 {
        out.push('-');
    }
    let mut n = INITIAL_N;
    let mut delta: u32 = 0;
    let mut bias = INITIAL_BIAS;
    let mut handled = basic;
    let total = input.len() as u32;
    while handled < total {
        let m = input.iter().map(|&c| c as u32).filter(|&c| c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(handled + 1)?)?;
        n = m;
        for &c in input {
            let c = c as u32;
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = if k <= bias {
                        T_MIN
                    } else if k >= bias + T_MAX {
                        T_MAX
                    } else {
                        k - bias
                    };
                    if q < t {
                        break;
                    }
                    out.push(digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                out.push(digit(q));
                bias = adapt(delta, handled + 1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta += 1;
        n += 1;
    }
    Some(out)
}

/// Decodes a Punycode label (without `xn--`).
pub(crate) fn punycode_decode(input: &str) -> Option<String> {
    let (basic, rest) = match input.rfind('-') {
        Some(i) => (&input[..i], &input[i + 1..]),
        None => ("", input),
    };
    if !basic.is_ascii() {
        return None;
    }
    let mut out: Vec<char> = basic.chars().collect();
    let mut n = INITIAL_N;
    let mut i: u32 = 0;
    let mut bias = INITIAL_BIAS;
    let mut bytes = rest.bytes().peekable();
    while bytes.peek().is_some() {
        let old_i = i;
        let mut w: u32 = 1;
        let mut k = BASE;
        loop {
            let b = bytes.next()?;
            let d = match b {
                b'a'..=b'z' => b - b'a',
                b'A'..=b'Z' => b - b'A',
                b'0'..=b'9' => b - b'0' + 26,
                _ => return None,
            } as u32;
            i = i.checked_add(d.checked_mul(w)?)?;
            let t = if k <= bias {
                T_MIN
            } else if k >= bias + T_MAX {
                T_MAX
            } else {
                k - bias
            };
            if d < t {
                break;
            }
            w = w.checked_mul(BASE - t)?;
            k += BASE;
        }
        let len = out.len() as u32 + 1;
        bias = adapt(i - old_i, len, old_i == 0);
        n = n.checked_add(i / len)?;
        i %= len;
        out.insert(i as usize, char::from_u32(n)?);
        i += 1;
    }
    Some(out.into_iter().collect())
}

/// Characters UTS #46 drops from domains.
fn ignored(c: char) -> bool {
    matches!(c, '\u{ad}' | '\u{200b}' | '\u{2060}' | '\u{feff}' | '\u{34f}' | '\u{180b}'..='\u{180d}' | '\u{180f}' | '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}' | '\u{e0001}' | '\u{e0020}'..='\u{e007f}')
}

fn disallowed(c: char) -> bool {
    let u = c as u32;
    matches!(u, 0xE000..=0xF8FF | 0xF0000..=0x10FFFF | 0xFDD0..=0xFDEF | 0xFFFD | 0xFFF9..=0xFFFB | 0x2FF0..=0x2FFF)
        || u & 0xFFFE == 0xFFFE
}

fn fold_keeping_deviations(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut buf = [0u8; 4];
    for c in s.chars() {
        if c == '\u{df}' || c == '\u{3c2}' {
            out.push(c);
        } else {
            out.push_str(&casefold(c.encode_utf8(&mut buf)));
        }
    }
    out
}

/// UTS #46 mapping with the non-transitional deviations: dropped characters removed, dots unified, compatibility
/// and case folding applied, result in NFC.
fn map_domain(domain: &str) -> Result<String, ()> {
    let kept: String = domain
        .chars()
        .filter(|&c| !ignored(c))
        .map(|c| match c {
            '\u{3002}' | '\u{ff0e}' | '\u{ff61}' => '.',
            _ => c,
        })
        .collect();
    if kept.chars().any(disallowed) {
        return Err(());
    }
    let mapped = nfkc(&fold_keeping_deviations(&nfkc(&kept)));
    let mapped: String =
        mapped.chars().map(|c| if matches!(c, '\u{3002}' | '\u{ff0e}' | '\u{ff61}') { '.' } else { c }).collect();
    if mapped.chars().any(disallowed) {
        return Err(());
    }
    Ok(nfc(&mapped))
}

/// Turns a domain into its ASCII form: mapped and normalised, non-ASCII labels Punycode-encoded.
/// Current limit: mapping is derived from NFKC and case folding of Unicode 14 instead of the IdnaMappingTable, and the CheckBidi and CheckJoiners rules are not applied; upgrade when a registry rule must be enforced exactly.
pub(crate) fn domain_to_ascii(domain: &str) -> Result<String, ()> {
    if domain.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_')) {
        let lower = domain.to_ascii_lowercase();
        if !lower.split('.').any(|label| label.starts_with("xn--")) {
            return Ok(lower);
        }
    }
    let mapped = map_domain(domain)?;
    let mut out = String::with_capacity(mapped.len());
    for (i, label) in mapped.split('.').enumerate() {
        if i > 0 {
            out.push('.');
        }
        if label.chars().next().is_some_and(is_mark) {
            return Err(());
        }
        if label.is_ascii() {
            if let Some(code) = label.strip_prefix("xn--") {
                let decoded = punycode_decode(code).ok_or(())?;
                if decoded.is_ascii() || map_domain(&decoded)? != decoded {
                    return Err(());
                }
            }
            out.push_str(label);
        } else {
            let chars: Vec<char> = label.chars().collect();
            out.push_str("xn--");
            out.push_str(&punycode_encode(&chars).ok_or(())?);
        }
    }
    Ok(out)
}

/// Decodes the `xn--` labels of an ASCII domain for display; labels that fail to decode stay as they are.
pub(crate) fn domain_to_unicode(domain: &str) -> String {
    domain
        .split('.')
        .map(|label| match label.strip_prefix("xn--").and_then(punycode_decode) {
            Some(decoded) => decoded,
            None => label.to_owned(),
        })
        .collect::<Vec<_>>()
        .join(".")
}
