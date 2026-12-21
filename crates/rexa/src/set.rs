//! `RegexSet`: which of several patterns match a haystack.

use crate::{Error, Regex, RegexBuilder};

/// Current limit: a set runs each pattern on its own, upgrade to one combined program if sets grow large.
/// Several patterns matched together.
#[derive(Clone, Debug)]
pub struct RegexSet {
    patterns: Vec<String>,
    regexes: Vec<Regex>,
}

impl RegexSet {
    pub fn new<I, S>(exprs: I) -> Result<RegexSet, Error>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        RegexSetBuilder::new(exprs).build()
    }

    pub fn empty() -> RegexSet {
        RegexSet { patterns: Vec::new(), regexes: Vec::new() }
    }

    pub fn is_match(&self, haystack: &str) -> bool {
        self.regexes.iter().any(|r| r.is_match(haystack))
    }

    pub fn is_match_at(&self, haystack: &str, start: usize) -> bool {
        self.regexes.iter().any(|r| r.is_match_at(haystack, start))
    }

    pub fn matches(&self, haystack: &str) -> SetMatches {
        self.matches_at(haystack, 0)
    }

    pub fn matches_at(&self, haystack: &str, start: usize) -> SetMatches {
        let matched: Vec<bool> = self.regexes.iter().map(|r| r.is_match_at(haystack, start)).collect();
        SetMatches { any: matched.contains(&true), matched }
    }

    pub fn len(&self) -> usize {
        self.regexes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.regexes.is_empty()
    }

    pub fn patterns(&self) -> &[String] {
        &self.patterns
    }
}

impl Default for RegexSet {
    fn default() -> Self {
        RegexSet::empty()
    }
}

/// Builds a `RegexSet` with the same options for every pattern.
#[derive(Clone, Debug)]
pub struct RegexSetBuilder {
    builders: Vec<RegexBuilder>,
}

impl RegexSetBuilder {
    pub fn new<I, S>(patterns: I) -> RegexSetBuilder
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        RegexSetBuilder { builders: patterns.into_iter().map(|p| RegexBuilder::new(p.as_ref())).collect() }
    }

    pub fn build(&self) -> Result<RegexSet, Error> {
        let regexes = self.builders.iter().map(RegexBuilder::build).collect::<Result<Vec<_>, _>>()?;
        Ok(RegexSet { patterns: regexes.iter().map(|r| r.as_str().to_string()).collect(), regexes })
    }

    fn each(&mut self, f: impl Fn(&mut RegexBuilder)) -> &mut RegexSetBuilder {
        self.builders.iter_mut().for_each(f);
        self
    }

    pub fn case_insensitive(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.each(|b| {
            b.case_insensitive(yes);
        })
    }

    pub fn multi_line(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.each(|b| {
            b.multi_line(yes);
        })
    }

    pub fn dot_matches_new_line(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.each(|b| {
            b.dot_matches_new_line(yes);
        })
    }

    pub fn swap_greed(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.each(|b| {
            b.swap_greed(yes);
        })
    }

    pub fn ignore_whitespace(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.each(|b| {
            b.ignore_whitespace(yes);
        })
    }

    pub fn unicode(&mut self, yes: bool) -> &mut RegexSetBuilder {
        self.each(|b| {
            b.unicode(yes);
        })
    }

    pub fn size_limit(&mut self, bytes: usize) -> &mut RegexSetBuilder {
        self.each(|b| {
            b.size_limit(bytes);
        })
    }

    pub fn dfa_size_limit(&mut self, _bytes: usize) -> &mut RegexSetBuilder {
        self
    }

    pub fn nest_limit(&mut self, limit: u32) -> &mut RegexSetBuilder {
        self.each(|b| {
            b.nest_limit(limit);
        })
    }
}

/// Which patterns of a set matched.
#[derive(Clone, Debug)]
pub struct SetMatches {
    any: bool,
    matched: Vec<bool>,
}

impl SetMatches {
    pub fn matched_any(&self) -> bool {
        self.any
    }

    pub fn matched_all(&self) -> bool {
        self.matched.iter().all(|&m| m)
    }

    pub fn matched(&self, index: usize) -> bool {
        self.matched.get(index).copied().unwrap_or(false)
    }

    pub fn len(&self) -> usize {
        self.matched.len()
    }

    pub fn is_empty(&self) -> bool {
        self.matched.is_empty()
    }

    pub fn iter(&self) -> SetMatchesIter<'_> {
        SetMatchesIter { it: self.matched.iter().enumerate() }
    }
}

impl IntoIterator for SetMatches {
    type Item = usize;
    type IntoIter = SetMatchesIntoIter;
    fn into_iter(self) -> SetMatchesIntoIter {
        SetMatchesIntoIter { it: self.matched.into_iter().enumerate() }
    }
}

impl<'a> IntoIterator for &'a SetMatches {
    type Item = usize;
    type IntoIter = SetMatchesIter<'a>;
    fn into_iter(self) -> SetMatchesIter<'a> {
        self.iter()
    }
}

/// Indices of the patterns that matched.
pub struct SetMatchesIter<'a> {
    it: std::iter::Enumerate<std::slice::Iter<'a, bool>>,
}

impl Iterator for SetMatchesIter<'_> {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        self.it.by_ref().find(|(_, m)| **m).map(|(i, _)| i)
    }
}

pub struct SetMatchesIntoIter {
    it: std::iter::Enumerate<std::vec::IntoIter<bool>>,
}

impl Iterator for SetMatchesIntoIter {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        self.it.by_ref().find(|(_, m)| *m).map(|(i, _)| i)
    }
}
