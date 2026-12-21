//! Cascade's own URL library, mirroring the `url` crate: WHATWG URL parsing and serialization, relative
//! resolution (`join`), hosts with IDNA, origins, setters, query and path editing, file paths, and
//! `form_urlencoded`.

mod encode;
pub mod form_urlencoded;
mod host;
mod idna;
mod norm_tables;
mod normalize;
mod origin;
mod parser;

pub use crate::host::Host;
pub use crate::origin::{OpaqueOrigin, Origin};

use crate::encode::Set;
use crate::parser::Parts;
use std::borrow::Borrow;
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::str::Split;

/// Why a URL did not parse or a setter refused.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParseError {
    EmptyHost,
    IdnaError,
    InvalidPort,
    InvalidIpv4Address,
    InvalidIpv6Address,
    InvalidDomainCharacter,
    RelativeUrlWithoutBase,
    RelativeUrlWithCannotBeABaseBase,
    SetHostOnCannotBeABaseUrl,
    Overflow,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            ParseError::EmptyHost => "empty host",
            ParseError::IdnaError => "invalid international domain name",
            ParseError::InvalidPort => "invalid port number",
            ParseError::InvalidIpv4Address => "invalid IPv4 address",
            ParseError::InvalidIpv6Address => "invalid IPv6 address",
            ParseError::InvalidDomainCharacter => "invalid domain character",
            ParseError::RelativeUrlWithoutBase => "relative URL without a base",
            ParseError::RelativeUrlWithCannotBeABaseBase => "relative URL with a cannot-be-a-base base",
            ParseError::SetHostOnCannotBeABaseUrl => "a cannot-be-a-base URL doesn't have a host to set",
            ParseError::Overflow => "URLs more than 4 GB are not supported",
        })
    }
}

impl std::error::Error for ParseError {}

pub(crate) fn is_special(scheme: &str) -> bool {
    matches!(scheme, "ftp" | "file" | "http" | "https" | "ws" | "wss")
}

pub(crate) fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        "ftp" => Some(21),
        _ => None,
    }
}

/// A parsed URL, kept both as components and as its serialization.
#[derive(Clone)]
pub struct Url {
    serialization: String,
    scheme_end: usize,
    /// Byte range of `userinfo@host:port` in the serialization.
    authority: (usize, usize),
    /// Byte range of the host in the serialization.
    host_range: (usize, usize),
    parts: Parts,
}

/// Options for `Url::options()`: currently the base URL relative input resolves against.
#[derive(Copy, Clone)]
pub struct ParseOptions<'a> {
    base_url: Option<&'a Url>,
}

impl<'a> ParseOptions<'a> {
    pub fn base_url(mut self, new: Option<&'a Url>) -> Self {
        self.base_url = new;
        self
    }

    pub fn parse(self, input: &str) -> Result<Url, ParseError> {
        parser::parse(input, self.base_url).map(Url::from_parts)
    }
}

impl Url {
    fn from_parts(parts: Parts) -> Url {
        use fmt::Write;
        let optional = |part: &Option<String>| part.as_ref().map_or(0, |p| p.len() + 1);
        let host_len = match &parts.host {
            Some(Host::Domain(d)) => d.len(),
            Some(_) => 41,
            None => 0,
        };
        let mut s = String::with_capacity(
            parts.scheme.len()
                + parts.path.len()
                + host_len
                + parts.username.len()
                + optional(&parts.password)
                + optional(&parts.query)
                + optional(&parts.fragment)
                + 12,
        );
        s.push_str(&parts.scheme);
        s.push(':');
        let scheme_end = parts.scheme.len();
        let (mut authority, mut host_range) = ((s.len(), s.len()), (s.len(), s.len()));
        if parts.has_authority {
            s.push_str("//");
            let start = s.len();
            if !parts.username.is_empty() || parts.password.is_some() {
                s.push_str(&parts.username);
                if let Some(pw) = &parts.password {
                    s.push(':');
                    s.push_str(pw);
                }
                s.push('@');
            }
            let host_start = s.len();
            match &parts.host {
                Some(Host::Domain(d)) => s.push_str(d),
                Some(h) => {
                    let _ = write!(s, "{h}");
                }
                None => {}
            }
            host_range = (host_start, s.len());
            if let Some(port) = parts.port {
                let _ = write!(s, ":{port}");
            }
            authority = (start, s.len());
        } else if parts.path.starts_with("//") {
            // Without "/." the path's leading "//" would read back as an authority.
            s.push_str("/.");
        }
        s.push_str(&parts.path);
        if let Some(q) = &parts.query {
            s.push('?');
            s.push_str(q);
        }
        if let Some(f) = &parts.fragment {
            s.push('#');
            s.push_str(f);
        }
        Url { serialization: s, scheme_end, authority, host_range, parts }
    }

    fn rebuild(&mut self) {
        *self = Url::from_parts(self.parts.clone());
    }

    /// Parses an absolute URL.
    pub fn parse(input: &str) -> Result<Url, ParseError> {
        Url::options().parse(input)
    }

    /// Parses an absolute URL and appends `name=value` pairs to its query.
    pub fn parse_with_params<I, K, V>(input: &str, iter: I) -> Result<Url, ParseError>
    where
        I: IntoIterator,
        I::Item: Borrow<(K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let mut url = Url::parse(input)?;
        url.query_pairs_mut().extend_pairs(iter);
        Ok(url)
    }

    /// Resolves `input` against this URL, like a link in a page at this address.
    pub fn join(&self, input: &str) -> Result<Url, ParseError> {
        Url::options().base_url(Some(self)).parse(input)
    }

    pub fn options<'a>() -> ParseOptions<'a> {
        ParseOptions { base_url: None }
    }

    pub fn as_str(&self) -> &str {
        &self.serialization
    }

    pub fn into_string(self) -> String {
        self.serialization
    }

    pub fn origin(&self) -> Origin {
        origin::url_origin(self)
    }

    pub fn scheme(&self) -> &str {
        &self.serialization[..self.scheme_end]
    }

    pub fn is_special(&self) -> bool {
        is_special(self.scheme())
    }

    pub fn has_authority(&self) -> bool {
        self.parts.has_authority
    }

    /// `userinfo@host:port`, or `""` without an authority.
    pub fn authority(&self) -> &str {
        &self.serialization[self.authority.0..self.authority.1]
    }

    pub fn cannot_be_a_base(&self) -> bool {
        self.parts.opaque
    }

    pub fn username(&self) -> &str {
        &self.parts.username
    }

    pub fn password(&self) -> Option<&str> {
        self.parts.password.as_deref()
    }

    pub fn has_host(&self) -> bool {
        self.parts.host.is_some()
    }

    /// The host as serialized: a domain, dotted IPv4, or bracketed IPv6.
    pub fn host_str(&self) -> Option<&str> {
        self.parts.host.as_ref().map(|_| &self.serialization[self.host_range.0..self.host_range.1])
    }

    pub fn host(&self) -> Option<Host<&str>> {
        self.parts.host.as_ref().map(|h| match h {
            Host::Domain(d) => Host::Domain(d.as_str()),
            Host::Ipv4(a) => Host::Ipv4(*a),
            Host::Ipv6(a) => Host::Ipv6(*a),
        })
    }

    pub fn domain(&self) -> Option<&str> {
        match &self.parts.host {
            Some(Host::Domain(d)) => Some(d),
            _ => None,
        }
    }

    /// The explicit port; `None` when it is the scheme's default.
    pub fn port(&self) -> Option<u16> {
        self.parts.port
    }

    pub fn port_or_known_default(&self) -> Option<u16> {
        self.parts.port.or_else(|| default_port(self.scheme()))
    }

    pub fn path(&self) -> &str {
        &self.parts.path
    }

    /// The path split at `/`, or `None` for a cannot-be-a-base URL.
    pub fn path_segments(&self) -> Option<Split<'_, char>> {
        self.parts.path.strip_prefix('/').map(|p| p.split('/'))
    }

    pub fn query(&self) -> Option<&str> {
        self.parts.query.as_deref()
    }

    pub fn query_pairs(&self) -> form_urlencoded::Parse<'_> {
        form_urlencoded::parse(self.parts.query.as_deref().unwrap_or("").as_bytes())
    }

    pub fn fragment(&self) -> Option<&str> {
        self.parts.fragment.as_deref()
    }

    pub fn set_fragment(&mut self, fragment: Option<&str>) {
        self.parts.fragment = fragment.map(|f| encode::encode(f, Set::Fragment));
        self.rebuild();
    }

    pub fn set_query(&mut self, query: Option<&str>) {
        let set = if self.is_special() { Set::SpecialQuery } else { Set::Query };
        self.parts.query = query.map(|q| encode::encode(q, set));
        self.rebuild();
    }

    /// Edits the query as form data; the URL updates when the serializer is dropped or finished.
    pub fn query_pairs_mut(&mut self) -> form_urlencoded::Serializer<'_, UrlQuery<'_>> {
        let query = self.parts.query.take().unwrap_or_default();
        form_urlencoded::Serializer::for_suffix(UrlQuery { url: Some(self), query }, 0)
    }

    pub fn set_path(&mut self, path: &str) {
        let special = self.is_special();
        self.parts.path = if self.parts.opaque {
            encode::encode(path, Set::C0Control)
        } else if path.is_empty() && !special {
            String::new()
        } else {
            let rest =
                path.strip_prefix('/').or_else(|| if special { path.strip_prefix('\\') } else { None }).unwrap_or(path);
            parser::parse_path(rest, special, Vec::new())
        };
        self.rebuild();
    }

    /// Edits the path segment by segment; the URL updates when the returned value is dropped.
    #[allow(clippy::result_unit_err)]
    pub fn path_segments_mut(&mut self) -> Result<PathSegmentsMut<'_>, ()> {
        if self.parts.opaque {
            return Err(());
        }
        Ok(PathSegmentsMut { url: self })
    }

    #[allow(clippy::result_unit_err)]
    pub fn set_port(&mut self, port: Option<u16>) -> Result<(), ()> {
        if self.parts.host.is_none() || self.parts.opaque || self.scheme() == "file" {
            return Err(());
        }
        self.parts.port = port.filter(|&p| default_port(self.scheme()) != Some(p));
        self.rebuild();
        Ok(())
    }

    pub fn set_host(&mut self, host: Option<&str>) -> Result<(), ParseError> {
        if self.parts.opaque {
            return Err(ParseError::SetHostOnCannotBeABaseUrl);
        }
        let special = self.is_special();
        let scheme = self.scheme().to_owned();
        match host {
            None | Some("") if scheme == "file" => self.parts.host = None,
            None | Some("") if special => return Err(ParseError::EmptyHost),
            None => {
                self.parts.host = None;
                self.parts.has_authority = false;
                self.parts.port = None;
                self.parts.username.clear();
                self.parts.password = None;
            }
            Some("") => {
                self.parts.host = None;
                self.parts.has_authority = true;
            }
            Some(h) => {
                let parsed = if special { Host::parse(h)? } else { Host::parse_opaque(h)? };
                self.parts.host = if scheme == "file" && parsed == Host::Domain("localhost".to_owned()) {
                    None
                } else {
                    Some(parsed)
                };
                self.parts.has_authority = true;
            }
        }
        if self.parts.has_authority && self.parts.path.is_empty() && special {
            self.parts.path.push('/');
        }
        self.rebuild();
        Ok(())
    }

    #[allow(clippy::result_unit_err)]
    pub fn set_ip_host(&mut self, address: IpAddr) -> Result<(), ()> {
        if self.parts.opaque {
            return Err(());
        }
        self.parts.host = Some(match address {
            IpAddr::V4(a) => Host::Ipv4(a),
            IpAddr::V6(a) => Host::Ipv6(a),
        });
        self.parts.has_authority = true;
        self.rebuild();
        Ok(())
    }

    fn can_have_credentials(&self) -> bool {
        self.parts.host.is_some() && !self.parts.opaque && self.scheme() != "file"
    }

    #[allow(clippy::result_unit_err)]
    pub fn set_username(&mut self, username: &str) -> Result<(), ()> {
        if !self.can_have_credentials() {
            return Err(());
        }
        self.parts.username = encode::encode(username, Set::Userinfo);
        self.rebuild();
        Ok(())
    }

    #[allow(clippy::result_unit_err)]
    pub fn set_password(&mut self, password: Option<&str>) -> Result<(), ()> {
        if !self.can_have_credentials() {
            return Err(());
        }
        self.parts.password = password.filter(|p| !p.is_empty()).map(|p| encode::encode(p, Set::Userinfo));
        self.rebuild();
        Ok(())
    }

    /// Changes the scheme, refusing changes the WHATWG setter refuses (special to non-special and back, `file`
    /// with credentials or a port).
    #[allow(clippy::result_unit_err)]
    pub fn set_scheme(&mut self, scheme: &str) -> Result<(), ()> {
        let mut chars = scheme.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
        if !valid {
            return Err(());
        }
        let new = scheme.to_ascii_lowercase();
        let old = self.scheme().to_owned();
        if is_special(&old) != is_special(&new) {
            return Err(());
        }
        if new == "file"
            && (!self.parts.username.is_empty() || self.parts.password.is_some() || self.parts.port.is_some())
        {
            return Err(());
        }
        if old == "file" && self.parts.host.is_none() && new != "file" {
            return Err(());
        }
        self.parts.scheme = new;
        if self.parts.port.is_some() && self.parts.port == default_port(&self.parts.scheme) {
            self.parts.port = None;
        }
        self.rebuild();
        Ok(())
    }

    /// Builds a `file:` URL from an absolute path.
    #[allow(clippy::result_unit_err)]
    pub fn from_file_path<P: AsRef<Path>>(path: P) -> Result<Url, ()> {
        let (host, segments) = file_segments(path.as_ref())?;
        let mut serialized = String::new();
        for seg in &segments {
            serialized.push('/');
            serialized.push_str(seg);
        }
        if serialized.is_empty() {
            serialized.push('/');
        }
        let mut parts = Url::parse("file:///").map_err(|_| ())?.parts;
        parts.host = host;
        parts.path = serialized;
        Ok(Url::from_parts(parts))
    }

    /// Like `from_file_path`, with a trailing `/` so relative joins land inside the directory.
    #[allow(clippy::result_unit_err)]
    pub fn from_directory_path<P: AsRef<Path>>(path: P) -> Result<Url, ()> {
        let mut url = Url::from_file_path(path)?;
        if !url.parts.path.ends_with('/') {
            url.parts.path.push('/');
            url.rebuild();
        }
        Ok(url)
    }

    /// Turns a `file:` URL back into a path of this platform.
    #[allow(clippy::result_unit_err)]
    pub fn to_file_path(&self) -> Result<PathBuf, ()> {
        if self.scheme() != "file" {
            return Err(());
        }
        let host = match &self.parts.host {
            None => None,
            Some(Host::Domain(d)) if d == "localhost" => None,
            Some(h) => Some(h.to_string()),
        };
        file_path(host, &self.parts.path)
    }
}

#[cfg(not(windows))]
fn file_segments(path: &Path) -> Result<(Option<Host<String>>, Vec<String>), ()> {
    use std::os::unix::ffi::OsStrExt;
    if !path.is_absolute() {
        return Err(());
    }
    let mut segments = Vec::new();
    for component in path.components().skip(1) {
        segments.push(encode::encode_bytes(component.as_os_str().as_bytes(), Set::PathSegment));
    }
    Ok((None, segments))
}

#[cfg(windows)]
fn file_segments(path: &Path) -> Result<(Option<Host<String>>, Vec<String>), ()> {
    use std::path::{Component, Prefix};
    let mut components = path.components();
    let mut host = None;
    let mut segments = Vec::new();
    match components.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => segments.push(format!("{}:", letter as char)),
            Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                host = Some(Host::parse(server.to_str().ok_or(())?).map_err(|_| ())?);
                segments.push(encode::encode(share.to_str().ok_or(())?, Set::PathSegment));
            }
            _ => return Err(()),
        },
        _ => return Err(()),
    }
    for component in components {
        if let Component::Normal(c) = component {
            segments.push(encode::encode(c.to_str().ok_or(())?, Set::PathSegment));
        }
    }
    Ok((host, segments))
}

#[cfg(not(windows))]
fn file_path(host: Option<String>, path: &str) -> Result<PathBuf, ()> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    if host.is_some() {
        return Err(());
    }
    let bytes = encode::decode(path.as_bytes());
    Ok(PathBuf::from(OsStr::from_bytes(&bytes)))
}

#[cfg(windows)]
fn file_path(host: Option<String>, path: &str) -> Result<PathBuf, ()> {
    let decoded = String::from_utf8(encode::decode(path.as_bytes())).map_err(|_| ())?;
    let text = decoded.replace('/', "\\");
    match host {
        Some(h) => Ok(PathBuf::from(format!("\\\\{h}{text}"))),
        None => {
            let rest = text.strip_prefix('\\').ok_or(())?;
            let b = rest.as_bytes();
            if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
                return Err(());
            }
            Ok(PathBuf::from(if b.len() == 2 { format!("{rest}\\") } else { rest.to_owned() }))
        }
    }
}

/// The query of a URL being edited by `query_pairs_mut`; written back when finished or dropped.
pub struct UrlQuery<'a> {
    url: Option<&'a mut Url>,
    query: String,
}

impl UrlQuery<'_> {
    fn write_back(&mut self) -> Option<()> {
        let url = self.url.as_mut()?;
        url.parts.query = Some(std::mem::take(&mut self.query));
        url.rebuild();
        Some(())
    }
}

impl<'a> form_urlencoded::Target for UrlQuery<'a> {
    fn as_mut_string(&mut self) -> &mut String {
        &mut self.query
    }
    fn finish(mut self) -> &'a mut Url {
        self.write_back();
        self.url.take().expect("UrlQuery finished twice")
    }
    type Finished = &'a mut Url;
}

impl Drop for UrlQuery<'_> {
    fn drop(&mut self) {
        self.write_back();
    }
}

/// Edits a URL's path one segment at a time, with the url crate's semantics; written back when dropped.
pub struct PathSegmentsMut<'a> {
    url: &'a mut Url,
}

impl PathSegmentsMut<'_> {
    pub fn clear(&mut self) -> &mut Self {
        self.url.parts.path = "/".to_owned();
        self
    }

    /// Removes a trailing empty segment, so `push` after `/a/` gives `/a/b` instead of `/a//b`.
    pub fn pop_if_empty(&mut self) -> &mut Self {
        let path = &mut self.url.parts.path;
        if path.len() > 1 && path.ends_with('/') {
            path.pop();
        }
        self
    }

    pub fn pop(&mut self) -> &mut Self {
        let path = &mut self.url.parts.path;
        if path.len() > 1 {
            let last = path[1..].rfind('/').map_or(1, |i| i + 1);
            path.truncate(last);
        }
        self
    }

    pub fn push(&mut self, segment: &str) -> &mut Self {
        self.extend(std::iter::once(segment))
    }

    pub fn extend<I>(&mut self, segments: I) -> &mut Self
    where
        I: IntoIterator,
        I::Item: AsRef<str>,
    {
        let set = if self.url.is_special() { Set::SpecialPathSegment } else { Set::PathSegment };
        for segment in segments {
            let segment = segment.as_ref();
            if matches!(segment, "." | "..") {
                continue;
            }
            let path = &mut self.url.parts.path;
            if path.len() > 1 || path.is_empty() {
                path.push('/');
            }
            encode::encode_into(path, segment, set);
        }
        self
    }
}

impl Drop for PathSegmentsMut<'_> {
    fn drop(&mut self) {
        self.url.rebuild();
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.serialization)
    }
}

impl fmt::Debug for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Url")
            .field("scheme", &self.scheme())
            .field("cannot_be_a_base", &self.cannot_be_a_base())
            .field("username", &self.username())
            .field("password", &self.password())
            .field("host", &self.host())
            .field("port", &self.port())
            .field("path", &self.path())
            .field("query", &self.query())
            .field("fragment", &self.fragment())
            .finish()
    }
}

impl PartialEq for Url {
    fn eq(&self, other: &Url) -> bool {
        self.serialization == other.serialization
    }
}

impl Eq for Url {}

impl PartialOrd for Url {
    fn partial_cmp(&self, other: &Url) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Url {
    fn cmp(&self, other: &Url) -> Ordering {
        self.serialization.cmp(&other.serialization)
    }
}

impl Hash for Url {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.serialization.hash(state)
    }
}

impl std::str::FromStr for Url {
    type Err = ParseError;
    fn from_str(input: &str) -> Result<Url, ParseError> {
        Url::parse(input)
    }
}

impl TryFrom<&str> for Url {
    type Error = ParseError;
    fn try_from(input: &str) -> Result<Url, ParseError> {
        Url::parse(input)
    }
}

impl AsRef<str> for Url {
    fn as_ref(&self) -> &str {
        &self.serialization
    }
}

impl From<Url> for String {
    fn from(url: Url) -> String {
        url.serialization
    }
}
