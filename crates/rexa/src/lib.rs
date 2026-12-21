//! Cascade's own regular expressions, mirroring the part of the `regex` crate the workspace uses: `Regex`,
//! `RegexBuilder`, `Captures`, `Match`, the `Replacer` trait, `NoExpand`, `escape` and `Error`.
//!
//! Matching runs on a Pike VM, so search time stays linear in the haystack like the original; there is no
//! lazy DFA, so it is slower on large inputs.

mod class;
mod compile;
mod dfa;
mod parse;
mod set;
mod vm;

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::ops::{Index, Range};
use std::sync::Arc;

use crate::compile::Program;
use crate::parse::Flags;

pub use crate::set::{RegexSet, RegexSetBuilder, SetMatches, SetMatchesIntoIter, SetMatchesIter};

/// Why a pattern could not be compiled.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Error {
    Syntax(String),
    CompiledTooBig(usize),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Syntax(s) => f.write_str(s),
            Error::CompiledTooBig(n) => write!(f, "Compiled regex exceeds size limit of {n} bytes."),
        }
    }
}

impl std::error::Error for Error {}

struct Inner {
    pattern: String,
    prog: Program,
    names: Vec<Option<String>>,
    /// Group count when every group takes part in every match.
    static_len: Option<usize>,
    map: HashMap<String, usize>,
    cache: std::sync::Mutex<Option<vm::Cache>>,
}

/// A compiled regular expression.
#[derive(Clone)]
pub struct Regex {
    inner: Arc<Inner>,
}

impl fmt::Debug for Regex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Regex").field(&self.inner.pattern).finish()
    }
}

impl fmt::Display for Regex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.inner.pattern)
    }
}

impl std::str::FromStr for Regex {
    type Err = Error;
    fn from_str(s: &str) -> Result<Regex, Error> {
        Regex::new(s)
    }
}

impl TryFrom<&str> for Regex {
    type Error = Error;
    fn try_from(s: &str) -> Result<Regex, Error> {
        Regex::new(s)
    }
}

impl TryFrom<String> for Regex {
    type Error = Error;
    fn try_from(s: String) -> Result<Regex, Error> {
        Regex::new(&s)
    }
}

impl Regex {
    pub fn new(re: &str) -> Result<Regex, Error> {
        RegexBuilder::new(re).build()
    }

    pub fn as_str(&self) -> &str {
        &self.inner.pattern
    }

    fn search(&self, haystack: &str, start: usize, nslots: usize, earliest: bool) -> Option<Vec<Option<usize>>> {
        if start > haystack.len() {
            return None;
        }
        // Another thread holding the cache just means this search allocates its own.
        let mut cache = self.inner.cache.try_lock().ok().and_then(|mut slot| slot.take()).unwrap_or_default();
        let found = vm::Vm::search(&self.inner.prog, haystack, nslots, &mut cache, start, earliest);
        if let Ok(mut slot) = self.inner.cache.try_lock() {
            *slot = Some(cache);
        }
        found
    }

    pub fn is_match(&self, haystack: &str) -> bool {
        self.is_match_at(haystack, 0)
    }

    pub fn is_match_at(&self, haystack: &str, start: usize) -> bool {
        self.search(haystack, start, 2, true).is_some()
    }

    pub fn shortest_match(&self, haystack: &str) -> Option<usize> {
        self.shortest_match_at(haystack, 0)
    }

    pub fn shortest_match_at(&self, haystack: &str, start: usize) -> Option<usize> {
        self.search(haystack, start, 2, true).and_then(|s| s[1])
    }

    pub fn find<'h>(&self, haystack: &'h str) -> Option<Match<'h>> {
        self.find_at(haystack, 0)
    }

    pub fn find_at<'h>(&self, haystack: &'h str, start: usize) -> Option<Match<'h>> {
        let s = self.search(haystack, start, 2, false)?;
        Some(Match::new(haystack, s[0]?, s[1]?))
    }

    pub fn find_iter<'r, 'h>(&'r self, haystack: &'h str) -> Matches<'r, 'h> {
        Matches { re: self, haystack, at: 0, last_match: None }
    }

    pub fn captures<'h>(&self, haystack: &'h str) -> Option<Captures<'h>> {
        self.captures_at(haystack, 0)
    }

    pub fn captures_at<'h>(&self, haystack: &'h str, start: usize) -> Option<Captures<'h>> {
        let slots = self.search(haystack, start, usize::MAX, false)?;
        Some(Captures { haystack, slots, inner: self.inner.clone() })
    }

    pub fn captures_iter<'r, 'h>(&'r self, haystack: &'h str) -> CaptureMatches<'r, 'h> {
        CaptureMatches { re: self, haystack, at: 0, last_match: None }
    }

    pub fn split<'r, 'h>(&'r self, haystack: &'h str) -> Split<'r, 'h> {
        Split { finder: self.find_iter(haystack), last: 0 }
    }

    pub fn splitn<'r, 'h>(&'r self, haystack: &'h str, limit: usize) -> SplitN<'r, 'h> {
        SplitN { splits: self.split(haystack), limit }
    }

    pub fn captures_len(&self) -> usize {
        self.inner.names.len()
    }

    /// The number of groups in every match, when that never varies; `None` is also returned when it cannot be
    /// proven (any group inside an alternation or an optional repetition).
    pub fn static_captures_len(&self) -> Option<usize> {
        self.inner.static_len
    }

    pub fn capture_names(&self) -> CaptureNames<'_> {
        CaptureNames { it: self.inner.names.iter() }
    }

    pub fn replace<'h, R: Replacer>(&self, haystack: &'h str, rep: R) -> Cow<'h, str> {
        self.replacen(haystack, 1, rep)
    }

    pub fn replace_all<'h, R: Replacer>(&self, haystack: &'h str, rep: R) -> Cow<'h, str> {
        self.replacen(haystack, 0, rep)
    }

    /// Replaces the first `limit` matches, or all of them when `limit` is 0.
    pub fn replacen<'h, R: Replacer>(&self, haystack: &'h str, limit: usize, mut rep: R) -> Cow<'h, str> {
        if let Some(lit) = rep.no_expansion() {
            let mut out = String::new();
            let mut last = 0;
            let mut any = false;
            for (i, m) in self.find_iter(haystack).enumerate() {
                if limit > 0 && i >= limit {
                    break;
                }
                any = true;
                out.push_str(&haystack[last..m.start()]);
                out.push_str(&lit);
                last = m.end();
            }
            if !any {
                return Cow::Borrowed(haystack);
            }
            out.push_str(&haystack[last..]);
            return Cow::Owned(out);
        }
        let mut out = String::new();
        let mut last = 0;
        let mut any = false;
        for (i, caps) in self.captures_iter(haystack).enumerate() {
            if limit > 0 && i >= limit {
                break;
            }
            any = true;
            let m = caps.get_match();
            out.push_str(&haystack[last..m.start()]);
            rep.replace_append(&caps, &mut out);
            last = m.end();
        }
        if !any {
            return Cow::Borrowed(haystack);
        }
        out.push_str(&haystack[last..]);
        Cow::Owned(out)
    }
}

/// Builds a `Regex` with flags and limits set up front.
#[derive(Clone, Debug)]
pub struct RegexBuilder {
    pattern: String,
    flags: Flags,
    size_limit: usize,
    nest_limit: u32,
    octal: bool,
}

impl RegexBuilder {
    pub fn new(pattern: &str) -> RegexBuilder {
        RegexBuilder {
            pattern: pattern.to_string(),
            flags: Flags { u: true, ..Flags::default() },
            size_limit: 10 * (1 << 20),
            nest_limit: 250,
            octal: false,
        }
    }

    pub fn build(&self) -> Result<Regex, Error> {
        let parsed = parse::parse(&self.pattern, self.flags, self.nest_limit, self.octal).map_err(Error::Syntax)?;
        let prog =
            compile::compile(&parsed.node, parsed.names.len(), self.size_limit).map_err(Error::CompiledTooBig)?;
        let map = parsed.names.iter().enumerate().filter_map(|(i, n)| Some((n.clone()?, i))).collect();
        let static_len = parse::always_participates(&parsed.node).then_some(parsed.names.len());
        Ok(Regex {
            inner: Arc::new(Inner {
                pattern: self.pattern.clone(),
                prog,
                names: parsed.names,
                static_len,
                map,
                cache: Default::default(),
            }),
        })
    }

    pub fn case_insensitive(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags.i = yes;
        self
    }

    pub fn multi_line(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags.m = yes;
        self
    }

    pub fn dot_matches_new_line(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags.s = yes;
        self
    }

    pub fn crlf(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags.crlf = yes;
        self
    }

    /// Current limit: only `\n` is honored as a line terminator, upgrade if another byte must end lines.
    pub fn line_terminator(&mut self, _byte: u8) -> &mut RegexBuilder {
        self
    }

    pub fn swap_greed(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags.swap = yes;
        self
    }

    pub fn ignore_whitespace(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags.x = yes;
        self
    }

    pub fn unicode(&mut self, yes: bool) -> &mut RegexBuilder {
        self.flags.u = yes;
        self
    }

    pub fn octal(&mut self, yes: bool) -> &mut RegexBuilder {
        self.octal = yes;
        self
    }

    pub fn size_limit(&mut self, bytes: usize) -> &mut RegexBuilder {
        self.size_limit = bytes;
        self
    }

    /// Accepted for compatibility; there is no lazy DFA to limit.
    pub fn dfa_size_limit(&mut self, _bytes: usize) -> &mut RegexBuilder {
        self
    }

    pub fn nest_limit(&mut self, limit: u32) -> &mut RegexBuilder {
        self.nest_limit = limit;
        self
    }
}

/// One match: a range of the haystack.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Match<'h> {
    haystack: &'h str,
    start: usize,
    end: usize,
}

impl<'h> Match<'h> {
    fn new(haystack: &'h str, start: usize, end: usize) -> Match<'h> {
        Match { haystack, start, end }
    }

    pub fn start(&self) -> usize {
        self.start
    }

    pub fn end(&self) -> usize {
        self.end
    }

    pub fn is_empty(&self) -> bool {
        self.start == self.end
    }

    pub fn len(&self) -> usize {
        self.end - self.start
    }

    pub fn range(&self) -> Range<usize> {
        self.start..self.end
    }

    pub fn as_str(&self) -> &'h str {
        &self.haystack[self.start..self.end]
    }
}

impl fmt::Debug for Match<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Match")
            .field("start", &self.start)
            .field("end", &self.end)
            .field("string", &self.as_str())
            .finish()
    }
}

impl<'h> From<Match<'h>> for &'h str {
    fn from(m: Match<'h>) -> &'h str {
        m.as_str()
    }
}

impl<'h> From<Match<'h>> for Range<usize> {
    fn from(m: Match<'h>) -> Range<usize> {
        m.range()
    }
}

/// The groups of one match.
pub struct Captures<'h> {
    haystack: &'h str,
    slots: Vec<Option<usize>>,
    inner: Arc<Inner>,
}

impl<'h> Captures<'h> {
    pub fn get(&self, i: usize) -> Option<Match<'h>> {
        let s = *self.slots.get(i * 2)?;
        let e = *self.slots.get(i * 2 + 1)?;
        Some(Match::new(self.haystack, s?, e?))
    }

    pub fn get_match(&self) -> Match<'h> {
        self.get(0).unwrap_or(Match::new(self.haystack, 0, 0))
    }

    pub fn name(&self, name: &str) -> Option<Match<'h>> {
        self.get(*self.inner.map.get(name)?)
    }

    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.inner.names.len()
    }

    pub fn iter<'c>(&'c self) -> SubCaptureMatches<'c, 'h> {
        SubCaptureMatches { caps: self, i: 0 }
    }

    /// Expands `$1`, `${1}`, `$name`, `${name}` and `$$` in `replacement`, appending to `dst`.
    pub fn expand(&self, replacement: &str, dst: &mut String) {
        let mut rest = replacement;
        while let Some(i) = rest.find('$') {
            dst.push_str(&rest[..i]);
            rest = &rest[i + 1..];
            if let Some(r) = rest.strip_prefix('$') {
                dst.push('$');
                rest = r;
                continue;
            }
            let (name, after) = if let Some(r) = rest.strip_prefix('{') {
                match r.find('}') {
                    Some(j) if j > 0 => (&r[..j], &r[j + 1..]),
                    _ => {
                        dst.push('$');
                        continue;
                    }
                }
            } else {
                let j = rest.find(|c: char| !(c == '_' || c.is_ascii_alphanumeric())).unwrap_or(rest.len());
                if j == 0 {
                    dst.push('$');
                    continue;
                }
                (&rest[..j], &rest[j..])
            };
            let m = match name.parse::<usize>() {
                Ok(n) => self.get(n),
                Err(_) => self.name(name),
            };
            if let Some(m) = m {
                dst.push_str(m.as_str());
            }
            rest = after;
        }
        dst.push_str(rest);
    }
}

impl fmt::Debug for Captures<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_map();
        for (i, name) in self.inner.names.iter().enumerate() {
            let m = self.get(i).map(|m| m.as_str());
            match name {
                Some(n) => d.entry(&format_args!("{i}/{n}"), &m),
                None => d.entry(&i, &m),
            };
        }
        d.finish()
    }
}

impl<'h> Index<usize> for Captures<'h> {
    type Output = str;
    fn index(&self, i: usize) -> &str {
        self.get(i).map(|m| m.as_str()).unwrap_or_else(|| panic!("no group at index '{i}'"))
    }
}

impl<'h, 'n> Index<&'n str> for Captures<'h> {
    type Output = str;
    fn index(&self, name: &'n str) -> &str {
        self.name(name).map(|m| m.as_str()).unwrap_or_else(|| panic!("no group named '{name}'"))
    }
}

/// Iterates over every group of a match, `None` for groups that did not take part.
pub struct SubCaptureMatches<'c, 'h> {
    caps: &'c Captures<'h>,
    i: usize,
}

impl<'h> Iterator for SubCaptureMatches<'_, 'h> {
    type Item = Option<Match<'h>>;
    fn next(&mut self) -> Option<Option<Match<'h>>> {
        if self.i >= self.caps.len() {
            return None;
        }
        self.i += 1;
        Some(self.caps.get(self.i - 1))
    }
}

/// Iterates over group names, `None` for unnamed groups.
pub struct CaptureNames<'r> {
    it: std::slice::Iter<'r, Option<String>>,
}

impl<'r> Iterator for CaptureNames<'r> {
    type Item = Option<&'r str>;
    fn next(&mut self) -> Option<Option<&'r str>> {
        self.it.next().map(|n| n.as_deref())
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.it.size_hint()
    }
}

impl ExactSizeIterator for CaptureNames<'_> {}

/// Moves past an empty match that touches the previous match's end, as the regex crate does.
fn next_search(
    re: &Regex,
    haystack: &str,
    at: &mut usize,
    last_match: &mut Option<usize>,
    nslots: usize,
) -> Option<Vec<Option<usize>>> {
    loop {
        if *at > haystack.len() {
            return None;
        }
        let slots = re.search(haystack, *at, nslots, false)?;
        let (s, e) = (slots[0]?, slots[1]?);
        if s == e && Some(e) == *last_match {
            *at = e + haystack[e..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        *at = e;
        *last_match = Some(e);
        return Some(slots);
    }
}

/// Iterates over successive non-overlapping matches.
pub struct Matches<'r, 'h> {
    re: &'r Regex,
    haystack: &'h str,
    at: usize,
    last_match: Option<usize>,
}

impl<'h> Iterator for Matches<'_, 'h> {
    type Item = Match<'h>;
    fn next(&mut self) -> Option<Match<'h>> {
        let s = next_search(self.re, self.haystack, &mut self.at, &mut self.last_match, 2)?;
        Some(Match::new(self.haystack, s[0]?, s[1]?))
    }
}

/// Iterates over the captures of successive non-overlapping matches.
pub struct CaptureMatches<'r, 'h> {
    re: &'r Regex,
    haystack: &'h str,
    at: usize,
    last_match: Option<usize>,
}

impl<'h> Iterator for CaptureMatches<'_, 'h> {
    type Item = Captures<'h>;
    fn next(&mut self) -> Option<Captures<'h>> {
        let slots = next_search(self.re, self.haystack, &mut self.at, &mut self.last_match, usize::MAX)?;
        Some(Captures { haystack: self.haystack, slots, inner: self.re.inner.clone() })
    }
}

/// The pieces of a haystack between matches.
pub struct Split<'r, 'h> {
    finder: Matches<'r, 'h>,
    last: usize,
}

impl<'h> Iterator for Split<'_, 'h> {
    type Item = &'h str;
    fn next(&mut self) -> Option<&'h str> {
        let hay = self.finder.haystack;
        match self.finder.next() {
            Some(m) => {
                let piece = &hay[self.last..m.start()];
                self.last = m.end();
                Some(piece)
            }
            None => {
                if self.last > hay.len() {
                    None
                } else {
                    let piece = &hay[self.last..];
                    self.last = hay.len() + 1;
                    Some(piece)
                }
            }
        }
    }
}

/// Like `Split`, but at most `limit` pieces; the last holds the rest of the haystack.
pub struct SplitN<'r, 'h> {
    splits: Split<'r, 'h>,
    limit: usize,
}

impl<'h> Iterator for SplitN<'_, 'h> {
    type Item = &'h str;
    fn next(&mut self) -> Option<&'h str> {
        if self.limit == 0 {
            return None;
        }
        self.limit -= 1;
        if self.limit > 0 {
            return self.splits.next();
        }
        let hay = self.splits.finder.haystack;
        if self.splits.last > hay.len() { None } else { Some(&hay[self.splits.last..]) }
    }
}

/// What to put in place of each match.
pub trait Replacer {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String);

    /// A fixed replacement that needs no per-match work, if there is one.
    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        None
    }

    fn by_ref(&mut self) -> ReplacerRef<'_, Self> {
        ReplacerRef(self)
    }
}

/// A borrowed replacer, from `Replacer::by_ref`.
#[derive(Debug)]
pub struct ReplacerRef<'a, R: ?Sized>(&'a mut R);

impl<R: Replacer + ?Sized> Replacer for ReplacerRef<'_, R> {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        self.0.replace_append(caps, dst)
    }
    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        self.0.no_expansion()
    }
}

fn literal_of(s: &str) -> Option<Cow<'_, str>> {
    if s.contains('$') { None } else { Some(Cow::Borrowed(s)) }
}

impl Replacer for &str {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        caps.expand(self, dst)
    }
    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        literal_of(self)
    }
}

impl Replacer for &String {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        caps.expand(self, dst)
    }
    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        literal_of(self)
    }
}

impl Replacer for String {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        caps.expand(self, dst)
    }
    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        literal_of(self)
    }
}

impl Replacer for Cow<'_, str> {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        caps.expand(self, dst)
    }
    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        literal_of(self)
    }
}

impl Replacer for &Cow<'_, str> {
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        caps.expand(self, dst)
    }
    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        literal_of(self)
    }
}

impl<F, T> Replacer for F
where
    F: FnMut(&Captures<'_>) -> T,
    T: AsRef<str>,
{
    fn replace_append(&mut self, caps: &Captures<'_>, dst: &mut String) {
        dst.push_str((*self)(caps).as_ref())
    }
}

/// Inserts the text as is, without `$` expansion.
#[derive(Clone, Debug)]
pub struct NoExpand<'t>(pub &'t str);

impl Replacer for NoExpand<'_> {
    fn replace_append(&mut self, _caps: &Captures<'_>, dst: &mut String) {
        dst.push_str(self.0)
    }
    fn no_expansion(&mut self) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed(self.0))
    }
}

/// Escapes every regex meta character so the text matches literally.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}
