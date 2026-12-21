//! Hosts: domains (IDNA to ASCII), IPv4 in all WHATWG spellings, bracketed IPv6, and opaque hosts of other schemes.

use crate::ParseError;
use crate::encode::{self, Set};
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};

/// The host of a URL.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Host<S = String> {
    Domain(S),
    Ipv4(Ipv4Addr),
    Ipv6(Ipv6Addr),
}

impl Host<&str> {
    pub fn to_owned(&self) -> Host<String> {
        match *self {
            Host::Domain(d) => Host::Domain(d.to_owned()),
            Host::Ipv4(a) => Host::Ipv4(a),
            Host::Ipv6(a) => Host::Ipv6(a),
        }
    }
}

impl Host<String> {
    /// Parses a host the way special schemes (http, https, ws, ...) do.
    pub fn parse(input: &str) -> Result<Host<String>, ParseError> {
        if let Some(inner) = input.strip_prefix('[') {
            let inner = inner.strip_suffix(']').ok_or(ParseError::InvalidIpv6Address)?;
            return parse_ipv6(inner).map(Host::Ipv6).ok_or(ParseError::InvalidIpv6Address);
        }
        let decoded;
        let text = if input.contains('%') {
            decoded = encode::decode(input.as_bytes());
            String::from_utf8_lossy(&decoded)
        } else {
            std::borrow::Cow::Borrowed(input)
        };
        let ascii = crate::idna::domain_to_ascii(&text).map_err(|_| ParseError::IdnaError)?;
        if ascii.is_empty() {
            return Err(ParseError::EmptyHost);
        }
        if ascii.bytes().any(forbidden_domain) {
            return Err(ParseError::InvalidDomainCharacter);
        }
        if ends_in_number(&ascii) {
            return parse_ipv4(&ascii).map(Host::Ipv4).ok_or(ParseError::InvalidIpv4Address);
        }
        Ok(Host::Domain(ascii))
    }

    /// Parses a host the way non-special schemes do: kept as written apart from percent-encoding.
    pub fn parse_opaque(input: &str) -> Result<Host<String>, ParseError> {
        if let Some(inner) = input.strip_prefix('[') {
            let inner = inner.strip_suffix(']').ok_or(ParseError::InvalidIpv6Address)?;
            return parse_ipv6(inner).map(Host::Ipv6).ok_or(ParseError::InvalidIpv6Address);
        }
        if input.bytes().any(forbidden_host) {
            return Err(ParseError::InvalidDomainCharacter);
        }
        Ok(Host::Domain(encode::encode(input, Set::C0Control)))
    }
}

impl<S: AsRef<str>> fmt::Display for Host<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Host::Domain(d) => f.write_str(d.as_ref()),
            Host::Ipv4(a) => write!(f, "{a}"),
            Host::Ipv6(a) => {
                f.write_str("[")?;
                write_ipv6(f, a)?;
                f.write_str("]")
            }
        }
    }
}

fn forbidden_host(b: u8) -> bool {
    matches!(
        b,
        0 | b'\t'
            | b'\n'
            | b'\r'
            | b' '
            | b'#'
            | b'/'
            | b':'
            | b'<'
            | b'>'
            | b'?'
            | b'@'
            | b'['
            | b'\\'
            | b']'
            | b'^'
            | b'|'
    )
}

fn forbidden_domain(b: u8) -> bool {
    forbidden_host(b) || b <= 0x1f || b == b'%' || b == 0x7f
}

/// WHATWG "ends in a number": the last label (ignoring one trailing dot) is decimal or `0x` hex.
fn ends_in_number(s: &str) -> bool {
    let mut parts: Vec<&str> = s.split('.').collect();
    if parts.last() == Some(&"") {
        if parts.len() == 1 {
            return false;
        }
        parts.pop();
    }
    let last = parts.last().copied().unwrap_or("");
    if !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    let hex = last.strip_prefix("0x").or_else(|| last.strip_prefix("0X"));
    hex.is_some_and(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn ipv4_number(part: &str) -> Option<u64> {
    if part.is_empty() {
        return None;
    }
    let (digits, radix) = if let Some(h) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
        (h, 16)
    } else if part.len() > 1 && part.starts_with('0') {
        (&part[1..], 8)
    } else {
        (part, 10)
    };
    if digits.is_empty() {
        return Some(0);
    }
    // Saturate instead of overflowing; anything past u32 range is rejected below.
    let mut n: u64 = 0;
    for c in digits.chars() {
        let d = c.to_digit(radix)? as u64;
        n = n.saturating_mul(radix as u64).saturating_add(d);
    }
    Some(n)
}

/// Parses IPv4 in WHATWG's forms: `1.2.3.4`, `0x7f.1`, `017700000001`, `127.1`.
pub(crate) fn parse_ipv4(s: &str) -> Option<Ipv4Addr> {
    let mut parts: Vec<&str> = s.split('.').collect();
    if parts.last() == Some(&"") && parts.len() > 1 {
        parts.pop();
    }
    if parts.len() > 4 {
        return None;
    }
    let numbers: Vec<u64> = parts.iter().map(|p| ipv4_number(p)).collect::<Option<_>>()?;
    let (last, rest) = numbers.split_last()?;
    if rest.iter().any(|&n| n > 255) {
        return None;
    }
    if *last >= 256u64.pow(5 - numbers.len() as u32) {
        return None;
    }
    let mut ip = *last;
    for (i, &n) in rest.iter().enumerate() {
        ip += n << (8 * (3 - i));
    }
    Some(Ipv4Addr::from(ip as u32))
}

/// Parses the text between IPv6 brackets, with `::` compression and a trailing dotted IPv4 part.
pub(crate) fn parse_ipv6(s: &str) -> Option<Ipv6Addr> {
    let input = s.as_bytes();
    let mut pieces = [0u16; 8];
    let mut piece = 0;
    let mut compress: Option<usize> = None;
    let mut i = 0;
    if input.first() == Some(&b':') {
        if input.get(1) != Some(&b':') {
            return None;
        }
        i = 2;
        piece = 1;
        compress = Some(1);
    }
    while i < input.len() {
        if piece == 8 {
            return None;
        }
        if input[i] == b':' {
            if compress.is_some() {
                return None;
            }
            i += 1;
            piece += 1;
            compress = Some(piece);
            continue;
        }
        let start = i;
        let mut value: u16 = 0;
        while i < input.len() && i - start < 4 && input[i].is_ascii_hexdigit() {
            value = value * 16 + (input[i] as char).to_digit(16)? as u16;
            i += 1;
        }
        if i < input.len() && input[i] == b'.' {
            if i == start || piece > 6 {
                return None;
            }
            let v4 = parse_dotted_v4(&input[start..])?;
            pieces[piece] = u16::from_be_bytes([v4[0], v4[1]]);
            pieces[piece + 1] = u16::from_be_bytes([v4[2], v4[3]]);
            piece += 2;
            break;
        }
        if i < input.len() {
            if input[i] != b':' {
                return None;
            }
            i += 1;
            if i == input.len() {
                return None;
            }
        }
        if i == start {
            return None;
        }
        pieces[piece] = value;
        piece += 1;
    }
    match compress {
        Some(c) => {
            let moved = piece - c;
            for k in (0..moved).rev() {
                pieces[8 - moved + k] = pieces[c + k];
                if 8 - moved + k != c + k {
                    pieces[c + k] = 0;
                }
            }
        }
        None if piece != 8 => return None,
        None => {}
    }
    Some(Ipv6Addr::from(pieces))
}

/// The strict dotted-decimal IPv4 allowed at the end of an IPv6 address.
fn parse_dotted_v4(input: &[u8]) -> Option<[u8; 4]> {
    let text = std::str::from_utf8(input).ok()?;
    let mut out = [0u8; 4];
    let mut n = 0;
    for part in text.split('.') {
        if n == 4
            || part.is_empty()
            || (part.len() > 1 && part.starts_with('0'))
            || !part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        out[n] = part.parse().ok()?;
        n += 1;
    }
    (n == 4).then_some(out)
}

/// WHATWG IPv6 serialization: lowercase hex, the longest run of two or more zero pieces as `::`, no dotted IPv4.
pub(crate) fn write_ipv6(f: &mut impl fmt::Write, a: &Ipv6Addr) -> fmt::Result {
    let s = a.segments();
    let (mut best, mut best_len) = (None, 1);
    let mut i = 0;
    while i < 8 {
        if s[i] == 0 {
            let start = i;
            while i < 8 && s[i] == 0 {
                i += 1;
            }
            if i - start > best_len {
                best = Some(start);
                best_len = i - start;
            }
        } else {
            i += 1;
        }
    }
    let mut i = 0;
    while i < 8 {
        if Some(i) == best {
            f.write_str(if i == 0 { "::" } else { ":" })?;
            i += best_len;
            continue;
        }
        write!(f, "{:x}", s[i])?;
        if i < 7 {
            f.write_str(":")?;
        }
        i += 1;
    }
    Ok(())
}
