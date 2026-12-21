//! This file implements Unicode normalisation for the `waylink` crate. It provides canonical (NFC), compatibility (NFKC) and case folding functions. Hangul syllables are handled by arithmetic on the Hangul constants instead of tables.
//!
//!
//! - Hangul constants `S_BASE`, `L_BASE`, `V_BASE`, `T_BASE`, and the counts `L_COUNT`, `V_COUNT`, `T_COUNT`, `N_COUNT`, `S_COUNT`.
//! - `combining_class(c)` and `is_mark(c)`: class and mark checks, using the tables in `norm_tables.rs`.
//! - `lookup`: finds the mapping for a character in a sorted table.
//! - `push_decomposed(c, compat, out)`: decomposes one character, canonically or compatibly.
//! - `reorder`: puts combining marks in canonical order.
//! - `compose_pair` and `compose`: combine characters into composed forms.
//! - `nfc`, `nfkc` and `casefold`: the public functions.

use crate::norm_tables::{CANON, CCC, COMPAT, COMPOSE, FOLD, MARKS};

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

fn combining_class(c: char) -> u8 {
    let c = c as u32;
    match CCC.binary_search_by(|&(lo, hi, _)| {
        if c < lo {
            std::cmp::Ordering::Greater
        } else if c > hi {
            std::cmp::Ordering::Less
        } else {
            std::cmp::Ordering::Equal
        }
    }) {
        Ok(i) => CCC[i].2,
        Err(_) => 0,
    }
}

pub(crate) fn is_mark(c: char) -> bool {
    let c = c as u32;
    MARKS
        .binary_search_by(|&(lo, hi)| {
            if c < lo {
                std::cmp::Ordering::Greater
            } else if c > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

fn lookup(table: &'static [(u32, &'static [u32])], c: char) -> Option<&'static [u32]> {
    table.binary_search_by_key(&(c as u32), |&(k, _)| k).ok().map(|i| table[i].1)
}

fn push_decomposed(c: char, compat: bool, out: &mut Vec<char>) {
    let cp = c as u32;
    if (S_BASE..S_BASE + S_COUNT).contains(&cp) {
        let s = cp - S_BASE;
        out.push(char::from_u32(L_BASE + s / N_COUNT).unwrap_or(c));
        out.push(char::from_u32(V_BASE + (s % N_COUNT) / T_COUNT).unwrap_or(c));
        if !s.is_multiple_of(T_COUNT) {
            out.push(char::from_u32(T_BASE + s % T_COUNT).unwrap_or(c));
        }
        return;
    }
    let found = if compat { lookup(&COMPAT, c).or_else(|| lookup(&CANON, c)) } else { lookup(&CANON, c) };
    match found {
        Some(seq) => out.extend(seq.iter().filter_map(|&u| char::from_u32(u))),
        None => out.push(c),
    }
}

fn reorder(v: &mut [char]) {
    let mut i = 0;
    while i < v.len() {
        if combining_class(v[i]) == 0 {
            i += 1;
            continue;
        }
        let mut j = i;
        while j < v.len() && combining_class(v[j]) != 0 {
            j += 1;
        }
        v[i..j].sort_by_key(|&c| combining_class(c));
        i = j;
    }
}

fn compose_pair(a: char, b: char) -> Option<char> {
    let (x, y) = (a as u32, b as u32);
    if (L_BASE..L_BASE + L_COUNT).contains(&x) && (V_BASE..V_BASE + V_COUNT).contains(&y) {
        return char::from_u32(S_BASE + ((x - L_BASE) * V_COUNT + (y - V_BASE)) * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&x)
        && (x - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&y)
    {
        return char::from_u32(x + (y - T_BASE));
    }
    COMPOSE.binary_search_by_key(&(x, y), |&(p, q, _)| (p, q)).ok().and_then(|i| char::from_u32(COMPOSE[i].2))
}

fn compose(v: &[char]) -> String {
    let mut out: Vec<char> = Vec::with_capacity(v.len());
    let mut starter: Option<usize> = None;
    let mut last = 0u8;
    for &c in v {
        let cc = combining_class(c);
        if let Some(si) = starter {
            let adjacent = out.len() == si + 1;
            if (adjacent || (last != 0 && last < cc))
                && let Some(p) = compose_pair(out[si], c)
            {
                out[si] = p;
                continue;
            }
        }
        if cc == 0 {
            starter = Some(out.len());
        }
        out.push(c);
        last = cc;
    }
    out.into_iter().collect()
}

pub(crate) fn nfc(s: &str) -> String {
    let mut v = Vec::with_capacity(s.len());
    for c in s.chars() {
        push_decomposed(c, false, &mut v);
    }
    reorder(&mut v);
    compose(&v)
}

pub(crate) fn nfkc(s: &str) -> String {
    let mut v = Vec::with_capacity(s.len());
    for c in s.chars() {
        push_decomposed(c, true, &mut v);
    }
    reorder(&mut v);
    compose(&v)
}

pub(crate) fn casefold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match lookup(&FOLD, c) {
            Some(seq) => out.extend(seq.iter().filter_map(|&u| char::from_u32(u))),
            None => out.push(c),
        }
    }
    out
}
