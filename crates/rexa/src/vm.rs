//! A Pike VM: runs every thread of the program in lock step over the haystack, so matching is linear in the
//! haystack length and gives leftmost-first results (the same ones a backtracker would find).

use crate::class::perl_word;
use crate::compile::{Inst, Program};
use crate::parse::Look;

/// The working memory of one search, kept between searches: allocating it again for every match cost more than
/// the matching itself on short, frequent matches.
#[derive(Default)]
pub(crate) struct Cache {
    clist: List,
    nlist: List,
    stack: Vec<Frame>,
    scratch: Vec<Option<usize>>,
    dfa: crate::dfa::Dfa,
}

/// Threads at one position, in priority order, each with its capture slots.
#[derive(Default)]
struct List {
    dense: Vec<usize>,
    sparse: Vec<usize>,
    caps: Vec<Option<usize>>,
}

impl List {
    /// Empties the list and sizes it for this program. Stale `sparse` entries are harmless in a sparse set.
    fn reset(&mut self, n: usize, nslots: usize) {
        self.dense.clear();
        self.sparse.resize(n, 0);
        self.caps.resize(n * nslots, None);
    }

    fn contains(&self, pc: usize) -> bool {
        let i = self.sparse[pc];
        i < self.dense.len() && self.dense[i] == pc
    }

    fn insert(&mut self, pc: usize) {
        self.sparse[pc] = self.dense.len();
        self.dense.push(pc);
    }
}

enum Frame {
    Explore(usize),
    Restore(usize, Option<usize>),
}

pub(crate) struct Vm<'a> {
    prog: &'a Program,
    hay: &'a str,
    nslots: usize,
    stack: &'a mut Vec<Frame>,
    scratch: &'a mut Vec<Option<usize>>,
}

enum Located {
    Found(usize, usize),
    Nothing,
    Unknown(usize),
}

fn skip(prog: &Program, hay: &str, at: usize) -> Option<usize> {
    let bytes = hay.as_bytes();
    let prefix = prog.prefix.as_bytes();
    if let [only] = prefix {
        return find_any(bytes, at, [*only; 3]);
    }
    if let [one, two, ..] = *prefix {
        let mut from = at;
        loop {
            let place = find_pair(bytes, from, one, two)?;
            if bytes[place..].starts_with(prefix) {
                return Some(place);
            }
            from = place + 1;
        }
    }
    if let Some([one, two]) = prog.heads {
        return find_sets(bytes, at, one, two);
    }
    let Some(first) = &prog.first else { return Some(at) };
    if bytes.get(at).is_some_and(|&b| first[usize::from(b)]) {
        return Some(at);
    }
    if let (Some(low), Some(high)) = (first.iter().position(|&b| b), first.iter().rposition(|&b| b))
        && high - low > 2
        && first[low..=high].iter().all(|&b| b)
    {
        return find_range(bytes, at, low as u8, high as u8);
    }
    let mut few = [0u8; 3];
    let mut count = 0;
    for byte in 0..=255u8 {
        if first[usize::from(byte)] {
            if count == few.len() {
                return bytes[at..].iter().position(|&b| first[usize::from(b)]).map(|i| at + i);
            }
            few[count] = byte;
            count += 1;
        }
    }
    if count == 0 {
        return None;
    }
    let spare = few[0];
    few[count..].fill(spare);
    find_any(bytes, at, few)
}

#[cfg(target_arch = "x86_64")]
fn find_any(bytes: &[u8], at: usize, wanted: [u8; 3]) -> Option<usize> {
    use std::arch::x86_64::{_mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8};
    let mut from = at;
    while let Some(block) = bytes.get(from..).and_then(|rest| rest.first_chunk::<16>()) {
        let mask = unsafe {
            let data = _mm_loadu_si128(block.as_ptr().cast());
            let [a, b, c] = wanted.map(|w| _mm_cmpeq_epi8(data, _mm_set1_epi8(w as i8)));
            _mm_movemask_epi8(_mm_or_si128(a, _mm_or_si128(b, c)))
        };
        if mask != 0 {
            return Some(from + mask.trailing_zeros() as usize);
        }
        from += 16;
    }
    bytes[from..].iter().position(|b| wanted.contains(b)).map(|i| from + i)
}

#[cfg(target_arch = "x86_64")]
fn find_pair(bytes: &[u8], at: usize, one: u8, two: u8) -> Option<usize> {
    use std::arch::x86_64::{_mm_and_si128, _mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_set1_epi8};
    let mut from = at;
    while let Some(block) = bytes.get(from..).and_then(|rest| rest.first_chunk::<17>()) {
        let mask = unsafe {
            let first = _mm_loadu_si128(block.as_ptr().cast());
            let second = _mm_loadu_si128(block.as_ptr().add(1).cast());
            _mm_movemask_epi8(_mm_and_si128(
                _mm_cmpeq_epi8(first, _mm_set1_epi8(one as i8)),
                _mm_cmpeq_epi8(second, _mm_set1_epi8(two as i8)),
            ))
        };
        if mask != 0 {
            return Some(from + mask.trailing_zeros() as usize);
        }
        from += 16;
    }
    bytes[from..].windows(2).position(|w| w == [one, two]).map(|i| from + i)
}

#[cfg(target_arch = "x86_64")]
fn find_sets(bytes: &[u8], at: usize, one: [u8; 2], two: [u8; 2]) -> Option<usize> {
    use std::arch::x86_64::{
        _mm_and_si128, _mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_or_si128, _mm_set1_epi8,
    };
    let mut from = at;
    while let Some(block) = bytes.get(from..).and_then(|rest| rest.first_chunk::<17>()) {
        let mask = unsafe {
            let either = |data, set: [u8; 2]| {
                _mm_or_si128(
                    _mm_cmpeq_epi8(data, _mm_set1_epi8(set[0] as i8)),
                    _mm_cmpeq_epi8(data, _mm_set1_epi8(set[1] as i8)),
                )
            };
            let first = _mm_loadu_si128(block.as_ptr().cast());
            let second = _mm_loadu_si128(block.as_ptr().add(1).cast());
            _mm_movemask_epi8(_mm_and_si128(either(first, one), either(second, two)))
        };
        if mask != 0 {
            return Some(from + mask.trailing_zeros() as usize);
        }
        from += 16;
    }
    bytes[from..].windows(2).position(|w| one.contains(&w[0]) && two.contains(&w[1])).map(|i| from + i)
}

#[cfg(target_arch = "x86_64")]
fn find_range(bytes: &[u8], at: usize, low: u8, high: u8) -> Option<usize> {
    use std::arch::x86_64::{
        _mm_cmpeq_epi8, _mm_loadu_si128, _mm_min_epu8, _mm_movemask_epi8, _mm_set1_epi8, _mm_sub_epi8,
    };
    let width = high - low;
    let mut from = at;
    while let Some(block) = bytes.get(from..).and_then(|rest| rest.first_chunk::<16>()) {
        let mask = unsafe {
            let shifted = _mm_sub_epi8(_mm_loadu_si128(block.as_ptr().cast()), _mm_set1_epi8(low as i8));
            _mm_movemask_epi8(_mm_cmpeq_epi8(_mm_min_epu8(shifted, _mm_set1_epi8(width as i8)), shifted))
        };
        if mask != 0 {
            return Some(from + mask.trailing_zeros() as usize);
        }
        from += 16;
    }
    bytes[from..].iter().position(|&b| (low..=high).contains(&b)).map(|i| from + i)
}

#[cfg(not(target_arch = "x86_64"))]
fn find_range(bytes: &[u8], at: usize, low: u8, high: u8) -> Option<usize> {
    bytes[at..].iter().position(|&b| (low..=high).contains(&b)).map(|i| at + i)
}

#[cfg(not(target_arch = "x86_64"))]
fn find_sets(bytes: &[u8], at: usize, one: [u8; 2], two: [u8; 2]) -> Option<usize> {
    bytes[at..].windows(2).position(|w| one.contains(&w[0]) && two.contains(&w[1])).map(|i| at + i)
}

#[cfg(not(target_arch = "x86_64"))]
fn find_any(bytes: &[u8], at: usize, wanted: [u8; 3]) -> Option<usize> {
    bytes[at..].iter().position(|b| wanted.contains(b)).map(|i| at + i)
}

#[cfg(not(target_arch = "x86_64"))]
fn find_pair(bytes: &[u8], at: usize, one: u8, two: u8) -> Option<usize> {
    bytes[at..].windows(2).position(|w| w == [one, two]).map(|i| at + i)
}

fn located(prog: &Program, hay: &str, dfa: &mut crate::dfa::Dfa, start: usize, earliest: bool) -> Located {
    let mut at = start;
    let mut spent = 0;
    loop {
        if prog.anchored && at > start {
            return Located::Nothing;
        }
        match skip(prog, hay, at) {
            Some(next) => at = next,
            None => return Located::Nothing,
        }
        if !hay.is_char_boundary(at) || spent > 4 * (at - start) + 4096 {
            return Located::Unknown(at);
        }
        match dfa.run(prog, hay.as_bytes(), at, earliest) {
            crate::dfa::Outcome::Match(end) => return Located::Found(at, end),
            crate::dfa::Outcome::NoMatch(end) => spent += end - at,
            crate::dfa::Outcome::GiveUp => return Located::Unknown(at),
        }
        if at >= hay.len() {
            return Located::Nothing;
        }
        at += hay[at..].chars().next().map_or(1, char::len_utf8);
    }
}

fn is_word(c: Option<char>, unicode: bool) -> bool {
    match c {
        None => false,
        Some(c) if c.is_ascii() || !unicode => c == '_' || c.is_ascii_alphanumeric(),
        Some(c) => perl_word(true).matches(c),
    }
}

fn look_ok(look: Look, hay: &str, at: usize) -> bool {
    let before = hay[..at].chars().next_back();
    let after = hay[at..].chars().next();
    match look {
        Look::StartText => at == 0,
        Look::EndText => at == hay.len(),
        Look::StartLine => before.is_none_or(|c| c == '\n'),
        Look::EndLine => after.is_none_or(|c| c == '\n'),
        Look::Word(u) => is_word(before, u) != is_word(after, u),
        Look::NotWord(u) => is_word(before, u) == is_word(after, u),
        Look::WordStart(u) => !is_word(before, u) && is_word(after, u),
        Look::WordEnd(u) => is_word(before, u) && !is_word(after, u),
    }
}

impl<'a> Vm<'a> {
    /// Runs one search with the cache's memory; see [`Vm::exec`].
    pub(crate) fn search(
        prog: &'a Program,
        hay: &'a str,
        nslots: usize,
        cache: &'a mut Cache,
        start: usize,
        earliest: bool,
    ) -> Option<Vec<Option<usize>>> {
        let nslots = nslots.min(prog.nslots).max(2);
        let Cache { clist, nlist, stack, scratch, dfa } = cache;
        let mut start = start;
        match located(prog, hay, dfa, start, earliest) {
            Located::Found(from, to) if nslots == 2 => return Some(vec![Some(from), Some(to)]),
            Located::Found(from, _) => start = from,
            Located::Nothing => return None,
            Located::Unknown(from) => start = from,
        }
        clist.reset(prog.insts.len(), nslots);
        nlist.reset(prog.insts.len(), nslots);
        stack.clear();
        scratch.clear();
        scratch.resize(nslots, None);
        Vm { prog, hay, nslots, stack, scratch }.exec(clist, nlist, start, earliest)
    }

    /// Adds `pc` and everything reachable from it without consuming input, taking capture slots from `scratch`.
    fn add(&mut self, list: &mut List, pc: usize, at: usize) {
        self.stack.push(Frame::Explore(pc));
        while let Some(frame) = self.stack.pop() {
            let mut pc = match frame {
                Frame::Explore(pc) => pc,
                Frame::Restore(slot, old) => {
                    self.scratch[slot] = old;
                    continue;
                }
            };
            loop {
                if list.contains(pc) {
                    break;
                }
                list.insert(pc);
                match &self.prog.insts[pc] {
                    Inst::Jmp(t) => pc = *t,
                    Inst::Split(a, b) => {
                        self.stack.push(Frame::Explore(*b));
                        pc = *a;
                    }
                    Inst::Save(slot) => {
                        if *slot < self.nslots {
                            self.stack.push(Frame::Restore(*slot, self.scratch[*slot]));
                            self.scratch[*slot] = Some(at);
                        }
                        pc += 1;
                    }
                    Inst::Look(l) => {
                        if !look_ok(*l, self.hay, at) {
                            break;
                        }
                        pc += 1;
                    }
                    Inst::Char(_) | Inst::Class(_) | Inst::Match => {
                        let n = self.nslots;
                        list.caps[pc * n..pc * n + n].copy_from_slice(self.scratch);
                        break;
                    }
                }
            }
        }
    }

    /// Finds the leftmost-first match starting at or after `start`. With `earliest`, stops at the first position
    /// where any match ends, which is enough for `is_match` and `shortest_match`.
    fn exec(&mut self, clist: &mut List, nlist: &mut List, start: usize, earliest: bool) -> Option<Vec<Option<usize>>> {
        let prog = self.prog;
        let hay = self.hay;
        let mut matched: Option<Vec<Option<usize>>> = None;
        let mut at = start;
        loop {
            if matched.is_none() && clist.dense.is_empty() {
                if prog.anchored && at > start {
                    break;
                }
                // Nothing is running: jump to the next place a match could start.
                match skip(prog, hay, at) {
                    Some(next) => at = next,
                    None => break,
                }
            }
            if matched.is_none() && (!prog.anchored || at == 0 || at == start) {
                self.scratch.iter_mut().for_each(|s| *s = None);
                self.add(clist, 0, at);
            }
            if clist.dense.is_empty() {
                // Lower-priority threads lose to this match.
                break;
            }
            let cur = hay[at..].chars().next();
            let next_at = at + cur.map_or(0, char::len_utf8);
            for i in 0..clist.dense.len() {
                let pc = clist.dense[i];
                let ok = match &prog.insts[pc] {
                    Inst::Char(ch) => cur == Some(*ch),
                    Inst::Class(k) => cur.is_some_and(|c| match prog.ascii.get(*k) {
                        Some(bits) if c.is_ascii() => bits >> (c as u32) & 1 != 0,
                        _ => prog.classes[*k].matches(c),
                    }),
                    Inst::Match => {
                        let ns = self.nslots;
                        let caps = clist.caps[pc * ns..pc * ns + ns].to_vec();
                        if earliest {
                            return Some(caps);
                        }
                        matched = Some(caps);
                        break;
                    }
                    _ => false,
                };
                if ok {
                    let ns = self.nslots;
                    self.scratch.copy_from_slice(&clist.caps[pc * ns..pc * ns + ns]);
                    self.add(nlist, pc + 1, next_at);
                }
            }
            std::mem::swap(clist, nlist);
            nlist.dense.clear();
            if cur.is_none() {
                break;
            }
            at = next_at;
        }
        matched
    }
}
