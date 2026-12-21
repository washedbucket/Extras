//! Unicode normalization (UAX #15): NFC, NFD, NFKC and NFKD, from tables generated out of the Unicode Character
//! Database (`unicode_data.rs`, `scripts/gen_unicode.py`). Hangul syllables are composed and decomposed by
//! formula.

use crate::unicode_data as data;

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

/// The Unicode version the tables follow.
pub const VERSION: &str = data::VERSION;

/// The canonical combining class of a character (0 for starters).
pub fn combining_class(c: char) -> u8 {
    let c = c as u32;
    match data::COMBINING.binary_search_by(|&(start, end, _)| {
        if end < c {
            std::cmp::Ordering::Less
        } else if start > c {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    }) {
        Ok(i) => data::COMBINING[i].2,
        Err(_) => 0,
    }
}

fn decompose_into(c: char, compat: bool, out: &mut Vec<char>) {
    let cp = c as u32;
    if (S_BASE..S_BASE + S_COUNT).contains(&cp) {
        let s = cp - S_BASE;
        out.push(char::from_u32(L_BASE + s / N_COUNT).expect("jamo"));
        out.push(char::from_u32(V_BASE + (s % N_COUNT) / T_COUNT).expect("jamo"));
        if !s.is_multiple_of(T_COUNT) {
            out.push(char::from_u32(T_BASE + s % T_COUNT).expect("jamo"));
        }
        return;
    }
    let (index, table): (&[(u32, u16, u8)], &[u32]) = if compat {
        (&data::COMPATIBLE_INDEX, &data::COMPATIBLE_DATA)
    } else {
        (&data::CANONICAL_INDEX, &data::CANONICAL_DATA)
    };
    match index.binary_search_by_key(&cp, |e| e.0) {
        Ok(i) => {
            let (_, at, len) = index[i];
            out.extend(
                table[at as usize..at as usize + len as usize]
                    .iter()
                    .map(|&x| char::from_u32(x).expect("table holds scalars")),
            );
        }
        Err(_) => out.push(c),
    }
}

/// Full decomposition in canonical order.
fn decompose(text: &str, compat: bool) -> Vec<char> {
    let mut out = Vec::with_capacity(text.len());
    for c in text.chars() {
        decompose_into(c, compat, &mut out);
    }
    // Canonical ordering: a stable sort of each run of non-starters by combining class.
    let mut i = 0;
    while i < out.len() {
        if combining_class(out[i]) == 0 {
            i += 1;
            continue;
        }
        let start = i;
        while i < out.len() && combining_class(out[i]) != 0 {
            i += 1;
        }
        out[start..i].sort_by_key(|&c| combining_class(c));
    }
    out
}

fn compose_pair(a: char, b: char) -> Option<char> {
    let (a, b) = (a as u32, b as u32);
    if (L_BASE..L_BASE + L_COUNT).contains(&a) && (V_BASE..V_BASE + V_COUNT).contains(&b) {
        return char::from_u32(S_BASE + ((a - L_BASE) * V_COUNT + (b - V_BASE)) * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&a)
        && (a - S_BASE).is_multiple_of(T_COUNT)
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&b)
    {
        return char::from_u32(a + (b - T_BASE));
    }
    data::COMPOSE.binary_search_by_key(&(a, b), |e| (e.0, e.1)).ok().and_then(|i| char::from_u32(data::COMPOSE[i].2))
}

fn compose(chars: Vec<char>) -> String {
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut starter: Option<usize> = None;
    let mut last: Option<u8> = None;
    for c in chars {
        let class = combining_class(c);
        if let Some(at) = starter {
            let blocked = last.is_some_and(|l| l == 0 || l >= class);
            if !blocked && let Some(joined) = compose_pair(out[at], c) {
                out[at] = joined;
                continue;
            }
        }
        if class == 0 {
            starter = Some(out.len());
            last = None;
        } else {
            last = Some(class);
        }
        out.push(c);
    }
    out.into_iter().collect()
}

pub fn nfd(text: &str) -> String {
    decompose(text, false).into_iter().collect()
}

pub fn nfkd(text: &str) -> String {
    decompose(text, true).into_iter().collect()
}

fn recompose(text: &str, compat: bool, lead: u8) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    while let Some(found) = bytes[done..].iter().position(|&b| b >= lead) {
        let mut start = done + found;
        while !text.is_char_boundary(start) {
            start -= 1;
        }
        if start > done {
            start -= 1;
            while !text.is_char_boundary(start) {
                start -= 1;
            }
        }
        let mut end = done + found + 1;
        while end < bytes.len() && (!text.is_char_boundary(end) || bytes[end] >= lead) {
            end += 1;
        }
        out.push_str(&text[done..start]);
        out.push_str(&compose(decompose(&text[start..end], compat)));
        done = end;
    }
    out.push_str(&text[done..]);
    out
}

pub fn nfc(text: &str) -> String {
    recompose(text, false, 0xCC)
}

pub fn nfkc(text: &str) -> String {
    recompose(text, true, 0x80)
}
