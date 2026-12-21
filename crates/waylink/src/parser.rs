//! The WHATWG URL parsing algorithm, written as plain functions over the input instead of a state machine:
//! absolute URLs, relative references against a base, `file:` quirks, and path dot-segment removal.

use crate::encode::{self, Set};
use crate::{Host, ParseError, Url, default_port, is_special};

/// A URL's components, already encoded; `Url` serializes them.
#[derive(Clone, Debug)]
pub(crate) struct Parts {
    pub scheme: String,
    /// Whether the serialization has `//` (an authority, maybe with an empty host).
    pub has_authority: bool,
    pub username: String,
    pub password: Option<String>,
    pub host: Option<Host<String>>,
    pub port: Option<u16>,
    pub path: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
    /// A cannot-be-a-base URL such as `mailto:x` or `data:...`, whose path is opaque.
    pub opaque: bool,
}

impl Parts {
    fn new(scheme: String) -> Parts {
        Parts {
            scheme,
            has_authority: false,
            username: String::new(),
            password: None,
            host: None,
            port: None,
            path: String::new(),
            query: None,
            fragment: None,
            opaque: false,
        }
    }

    fn special(&self) -> bool {
        is_special(&self.scheme)
    }

    fn set_query_fragment(&mut self, query: Option<&str>, fragment: Option<&str>) {
        let set = if self.special() { Set::SpecialQuery } else { Set::Query };
        self.query = query.map(|q| encode::encode(q, set));
        self.fragment = fragment.map(|f| encode::encode(f, Set::Fragment));
    }
}

pub(crate) fn parse(input: &str, base: Option<&Url>) -> Result<Parts, ParseError> {
    let trimmed = input.trim_matches(|c: char| c <= ' ');
    let cleaned: String;
    let s = if trimmed.contains(['\t', '\n', '\r']) {
        cleaned = trimmed.chars().filter(|c| !matches!(c, '\t' | '\n' | '\r')).collect();
        cleaned.as_str()
    } else {
        trimmed
    };
    if let Some((scheme, rest)) = split_scheme(s) {
        let scheme = scheme.to_ascii_lowercase();
        if scheme == "file" {
            return parse_file(rest, base.filter(|b| b.scheme() == "file"));
        }
        if is_special(&scheme) {
            if let Some(b) = base
                && b.scheme() == scheme
                && !rest.starts_with(['/', '\\'])
            {
                return relative(rest, b);
            }
            return authority(scheme, rest.trim_start_matches(['/', '\\']));
        }
        if let Some(r) = rest.strip_prefix("//") {
            return authority(scheme, r);
        }
        let mut p = Parts::new(scheme);
        let (path, query, fragment) = split_tail(rest);
        if let Some(abs) = path.strip_prefix('/') {
            p.path = parse_path(abs, false, Vec::new());
        } else {
            p.opaque = true;
            p.path = encode::encode(path, Set::C0Control);
        }
        p.set_query_fragment(query, fragment);
        return Ok(p);
    }
    let base = base.ok_or(ParseError::RelativeUrlWithoutBase)?;
    if base.cannot_be_a_base() {
        let fragment = s.strip_prefix('#').ok_or(ParseError::RelativeUrlWithCannotBeABaseBase)?;
        let mut p = base.parts.clone();
        p.fragment = Some(encode::encode(fragment, Set::Fragment));
        return Ok(p);
    }
    if base.scheme() == "file" {
        return parse_file(s, Some(base));
    }
    relative(s, base)
}

/// Splits `scheme:rest`; `None` when the text before the first `:` is not a valid scheme.
fn split_scheme(s: &str) -> Option<(&str, &str)> {
    let colon = s.find(':')?;
    let scheme = &s[..colon];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    Some((scheme, &s[colon + 1..]))
}

/// Splits `path?query#fragment`.
fn split_tail(s: &str) -> (&str, Option<&str>, Option<&str>) {
    let (before, fragment) = match s.find('#') {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    };
    match before.find('?') {
        Some(i) => (&before[..i], Some(&before[i + 1..]), fragment),
        None => (before, None, fragment),
    }
}

fn is_single_dot(s: &str) -> bool {
    s == "." || s.eq_ignore_ascii_case("%2e")
}

fn is_double_dot(s: &str) -> bool {
    matches!(s.len(), 2 | 4 | 6) && ["..", ".%2e", "%2e.", "%2e%2e"].iter().any(|dots| s.eq_ignore_ascii_case(dots))
}

/// Parses path text that follows a leading separator, on top of `segments`, removing `.` and `..`. Returns the
/// serialized path, always starting with `/`.
pub(crate) fn parse_path(input: &str, special: bool, segments: Vec<String>) -> String {
    let separator = |c: char| c == '/' || (special && c == '\\');
    let mut out = String::with_capacity(input.len() + 1);
    for segment in &segments {
        out.push('/');
        out.push_str(segment);
    }
    let mut parts = input.split(separator).peekable();
    while let Some(seg) = parts.next() {
        let last = parts.peek().is_none();
        if is_double_dot(seg) {
            out.truncate(out.rfind('/').unwrap_or(0));
            if last {
                out.push('/');
            }
        } else if is_single_dot(seg) {
            if last {
                out.push('/');
            }
        } else {
            out.push('/');
            encode::encode_into(&mut out, seg, Set::Path);
        }
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}
/// The segments of a base path without its last one, for resolving a relative path.
fn base_dir(base: &Url) -> Vec<String> {
    let mut segs: Vec<String> =
        base.parts.path.strip_prefix('/').map(|p| p.split('/').map(str::to_owned).collect()).unwrap_or_default();
    segs.pop();
    segs
}

fn relative(rest: &str, base: &Url) -> Result<Parts, ParseError> {
    let special = base.is_special();
    let is_slash = |c: char| c == '/' || (special && c == '\\');
    let mut p = base.parts.clone();
    p.fragment = None;
    let mut chars = rest.chars();
    match chars.next() {
        Some(c) if is_slash(c) => {
            if chars.next().is_some_and(is_slash) {
                let r = if special { rest.trim_start_matches(['/', '\\']) } else { &rest[2..] };
                return authority(p.scheme, r);
            }
            let (path, query, fragment) = split_tail(&rest[1..]);
            p.path = parse_path(path, special, Vec::new());
            p.set_query_fragment(query, fragment);
        }
        None => {}
        Some('?') => {
            let (_, query, fragment) = split_tail(rest);
            p.set_query_fragment(query, fragment);
        }
        Some('#') => {
            p.fragment = Some(encode::encode(&rest[1..], Set::Fragment));
        }
        Some(_) => {
            let (path, query, fragment) = split_tail(rest);
            let dir = if p.has_authority && p.path.is_empty() { Vec::new() } else { base_dir(base) };
            p.path = parse_path(path, special, dir);
            p.set_query_fragment(query, fragment);
        }
    }
    Ok(p)
}

fn split_host_port(s: &str) -> Result<(&str, Option<&str>), ParseError> {
    if s.starts_with('[') {
        let close = s.find(']').ok_or(ParseError::InvalidIpv6Address)?;
        let (host, after) = s.split_at(close + 1);
        return match after {
            "" => Ok((host, None)),
            _ => after.strip_prefix(':').map(|p| (host, Some(p))).ok_or(ParseError::InvalidPort),
        };
    }
    Ok(match s.find(':') {
        Some(i) => (&s[..i], Some(&s[i + 1..])),
        None => (s, None),
    })
}

pub(crate) fn parse_port(port: Option<&str>, scheme: &str) -> Result<Option<u16>, ParseError> {
    let Some(text) = port.filter(|p| !p.is_empty()) else {
        return Ok(None);
    };
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ParseError::InvalidPort);
    }
    let value =
        text.bytes().try_fold(0u32, |n, b| n.checked_mul(10)?.checked_add((b - b'0') as u32).filter(|&v| v <= 65535));
    let value = value.ok_or(ParseError::InvalidPort)? as u16;
    Ok(if default_port(scheme) == Some(value) { None } else { Some(value) })
}

/// Parses `userinfo@host:port/path?query#fragment` after the scheme's slashes.
fn authority(scheme: String, r: &str) -> Result<Parts, ParseError> {
    let mut p = Parts::new(scheme);
    let special = p.special();
    p.has_authority = true;
    let end = r.find(|c: char| matches!(c, '/' | '?' | '#') || (special && c == '\\')).unwrap_or(r.len());
    let (auth, tail) = r.split_at(end);
    let (userinfo, hostport) = match auth.rfind('@') {
        Some(i) => (Some(&auth[..i]), &auth[i + 1..]),
        None => (None, auth),
    };
    if let Some(info) = userinfo {
        let (user, pass) = match info.find(':') {
            Some(i) => (&info[..i], Some(&info[i + 1..])),
            None => (info, None),
        };
        p.username = encode::encode(user, Set::Userinfo);
        p.password = pass.filter(|s| !s.is_empty()).map(|s| encode::encode(s, Set::Userinfo));
    }
    let (host, port) = split_host_port(hostport)?;
    if host.is_empty() {
        if special || userinfo.is_some() || port.is_some() {
            return Err(ParseError::EmptyHost);
        }
    } else {
        p.host = Some(if special { Host::parse(host)? } else { Host::parse_opaque(host)? });
    }
    p.port = parse_port(port, &p.scheme)?;
    let (path, query, fragment) = split_tail(tail);
    p.path = match path.chars().next() {
        None if special => "/".to_owned(),
        None => String::new(),
        Some(_) => parse_path(&path[1..], special, Vec::new()),
    };
    p.set_query_fragment(query, fragment);
    Ok(p)
}

fn is_drive_letter(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && matches!(b[1], b':' | b'|')
}

fn starts_with_drive_letter(s: &str) -> bool {
    s.len() >= 2 && is_drive_letter(&s[..2]) && matches!(s.as_bytes().get(2), None | Some(b'/' | b'\\' | b'?' | b'#'))
}

/// Writes `C|` as `C:` in the first segment of a file path.
fn normalize_drive(path: &mut String) {
    let b = path.as_bytes();
    if b.len() >= 3
        && b[0] == b'/'
        && b[1].is_ascii_alphabetic()
        && b[2] == b'|'
        && matches!(b.get(3), None | Some(b'/'))
    {
        path.replace_range(2..3, ":");
    }
}

/// Current limit: covers the common file: forms (file:///p, file://host/p, file:/p, file:p, drive letters) but not every drive-letter `..` quirk of the spec, upgrade if Windows paths with `..` above the drive must resolve exactly.
fn parse_file(rest: &str, base: Option<&Url>) -> Result<Parts, ParseError> {
    let mut p = Parts::new("file".to_owned());
    p.has_authority = true;
    let is_slash = |c: char| c == '/' || c == '\\';
    let mut chars = rest.chars();
    let first = chars.next();
    let second = chars.next();
    if first.is_some_and(is_slash) && second.is_some_and(is_slash) {
        let r = &rest[2..];
        let end = r.find(['/', '\\', '?', '#']).unwrap_or(r.len());
        let host = &r[..end];
        if is_drive_letter(host) {
            let (path, query, fragment) = split_tail(r);
            p.path = parse_path(path, true, Vec::new());
            p.set_query_fragment(query, fragment);
        } else {
            if !host.is_empty() {
                let parsed = Host::parse(host)?;
                if parsed != Host::Domain("localhost".to_owned()) {
                    p.host = Some(parsed);
                }
            }
            let (path, query, fragment) = split_tail(&r[end..]);
            p.path = match path.chars().next() {
                None => "/".to_owned(),
                Some(_) => parse_path(&path[1..], true, Vec::new()),
            };
            p.set_query_fragment(query, fragment);
        }
    } else if first.is_some_and(is_slash) {
        if let Some(b) = base {
            p.host = b.parts.host.clone();
        }
        let (path, query, fragment) = split_tail(&rest[1..]);
        p.path = parse_path(path, true, Vec::new());
        p.set_query_fragment(query, fragment);
    } else if let Some(b) = base {
        p.host = b.parts.host.clone();
        match first {
            None => {
                p.path = b.parts.path.clone();
                p.query = b.parts.query.clone();
            }
            Some('?') => {
                p.path = b.parts.path.clone();
                let (_, query, fragment) = split_tail(rest);
                p.set_query_fragment(query, fragment);
            }
            Some('#') => {
                p.path = b.parts.path.clone();
                p.query = b.parts.query.clone();
                p.fragment = Some(encode::encode(&rest[1..], Set::Fragment));
            }
            Some(_) => {
                let dir = if starts_with_drive_letter(rest) { Vec::new() } else { base_dir(b) };
                let (path, query, fragment) = split_tail(rest);
                p.path = parse_path(path, true, dir);
                p.set_query_fragment(query, fragment);
            }
        }
    } else {
        let (path, query, fragment) = split_tail(rest);
        p.path = parse_path(path, true, Vec::new());
        p.set_query_fragment(query, fragment);
    }
    normalize_drive(&mut p.path);
    Ok(p)
}
