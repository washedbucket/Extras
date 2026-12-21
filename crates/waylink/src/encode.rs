//! Percent-encoding with the WHATWG encode sets, and percent-decoding.

/// Which bytes an encode set leaves alone; everything else becomes `%XX`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Set {
    C0Control,
    Fragment,
    Query,
    SpecialQuery,
    Path,
    PathSegment,
    SpecialPathSegment,
    Userinfo,
}

fn in_set(set: Set, b: u8) -> bool {
    if !(0x20..=0x7e).contains(&b) {
        return true;
    }
    let fragment = matches!(b, b' ' | b'"' | b'<' | b'>' | b'`');
    let query = matches!(b, b' ' | b'"' | b'#' | b'<' | b'>');
    // Mirrors the url crate's PATH set: the query set plus ` ? { }.
    let path = query || matches!(b, b'`' | b'?' | b'{' | b'}');
    match set {
        Set::C0Control => false,
        Set::Fragment => fragment,
        Set::Query => query,
        Set::SpecialQuery => query || b == b'\'',
        Set::Path => path,
        Set::PathSegment => path || matches!(b, b'/' | b'%'),
        Set::SpecialPathSegment => path || matches!(b, b'/' | b'%' | b'\\'),
        Set::Userinfo => path || matches!(b, b'/' | b':' | b';' | b'=' | b'@' | b'[' | b'\\' | b']' | b'^' | b'|'),
    }
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

pub(crate) fn encode_into(out: &mut String, s: &str, set: Set) {
    let mut done = 0;
    for (i, b) in s.bytes().enumerate() {
        if in_set(set, b) {
            out.push_str(s.get(done..i).unwrap_or_default());
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 15) as usize] as char);
            done = i + 1;
        }
    }
    out.push_str(s.get(done..).unwrap_or_default());
}
pub(crate) fn encode(s: &str, set: Set) -> String {
    let mut out = String::with_capacity(s.len());
    encode_into(&mut out, s, set);
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Decodes `%XX` escapes; a `%` not followed by two hex digits stays as it is.
pub(crate) fn decode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if input[i] == b'%'
            && let (Some(h), Some(l)) =
                (input.get(i + 1).copied().and_then(hex_val), input.get(i + 2).copied().and_then(hex_val))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(input[i]);
        i += 1;
    }
    out
}

/// Like `encode`, for bytes that may not be UTF-8 (Unix file names).
#[allow(dead_code)]
pub(crate) fn encode_bytes(bytes: &[u8], set: Set) -> String {
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if in_set(set, b) {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 15) as usize] as char);
        } else {
            out.push(b as char);
        }
    }
    out
}
