//! Character classes: sorted ranges for the common case, plus predicates for Unicode properties we have no
//! tables for, combined with the set operations regex syntax allows (`&&`, `--`, `~~`, negation).

/// A set of characters.
#[derive(Clone, Debug)]
pub(crate) enum Class {
    /// Sorted, non-overlapping, non-adjacent inclusive ranges.
    Ranges(Vec<(char, char)>),
    Pred(Pred),
    Union(Vec<Class>),
    Not(Box<Class>),
    And(Box<Class>, Box<Class>),
    Minus(Box<Class>, Box<Class>),
    Xor(Box<Class>, Box<Class>),
}

/// Unicode properties tested with `char` methods instead of tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pred {
    Word,
    Digit,
    Space,
    Letter,
    Upper,
    Lower,
    Number,
    Alphabetic,
    Punct,
    Symbol,
    Separator,
    Control,
    Mark,
}

fn in_ranges(c: char, ranges: &[(u32, u32)]) -> bool {
    let c = c as u32;
    ranges.iter().any(|&(lo, hi)| lo <= c && c <= hi)
}

/// Current limit: combining marks, symbols, punctuation and "other number" are approximated by block ranges instead of the Unicode general category tables, upgrade with generated tables if exact categories matter.
const MARKS: &[(u32, u32)] = &[
    (0x300, 0x36f),
    (0x483, 0x489),
    (0x591, 0x5bd),
    (0x5bf, 0x5bf),
    (0x5c1, 0x5c2),
    (0x5c4, 0x5c5),
    (0x5c7, 0x5c7),
    (0x610, 0x61a),
    (0x64b, 0x65f),
    (0x670, 0x670),
    (0x6d6, 0x6dc),
    (0x6df, 0x6e4),
    (0x6e7, 0x6e8),
    (0x6ea, 0x6ed),
    (0x900, 0x903),
    (0x93a, 0x94f),
    (0x951, 0x957),
    (0x962, 0x963),
    (0x981, 0x983),
    (0x9bc, 0x9d7),
    (0xe31, 0xe31),
    (0xe34, 0xe3a),
    (0xe47, 0xe4e),
    (0x1ab0, 0x1aff),
    (0x1dc0, 0x1dff),
    (0x20d0, 0x20ff),
    (0x302a, 0x302f),
    (0x3099, 0x309a),
    (0xfe00, 0xfe0f),
    (0xfe20, 0xfe2f),
    (0x1f3fb, 0x1f3ff),
    (0xe0100, 0xe01ef),
];

const OTHER_NUMBER: &[(u32, u32)] = &[
    (0xb2, 0xb3),
    (0xb9, 0xb9),
    (0xbc, 0xbe),
    (0x2070, 0x209f),
    (0x2150, 0x218f),
    (0x2460, 0x24ff),
    (0x2776, 0x2793),
    (0x3007, 0x3007),
    (0x3021, 0x3029),
    (0x3038, 0x303a),
    (0x3192, 0x3195),
    (0x3220, 0x3229),
    (0x3248, 0x325f),
    (0x3280, 0x3289),
    (0x32b1, 0x32bf),
    (0x16ee, 0x16f0),
    (0x2160, 0x2188),
];

const PUNCT: &[(u32, u32)] = &[
    (0xa1, 0xa1),
    (0xa7, 0xa7),
    (0xab, 0xab),
    (0xb6, 0xb7),
    (0xbb, 0xbb),
    (0xbf, 0xbf),
    (0x37e, 0x37e),
    (0x387, 0x387),
    (0x55a, 0x55f),
    (0x589, 0x58a),
    (0x5be, 0x5be),
    (0x5c0, 0x5c0),
    (0x5c3, 0x5c3),
    (0x5f3, 0x5f4),
    (0x60c, 0x60d),
    (0x61b, 0x61f),
    (0x66a, 0x66d),
    (0x6d4, 0x6d4),
    (0x964, 0x965),
    (0xe4f, 0xe4f),
    (0xe5a, 0xe5b),
    (0x2010, 0x2027),
    (0x2030, 0x205e),
    (0x2308, 0x230b),
    (0x2329, 0x232a),
    (0x2768, 0x2775),
    (0x27c5, 0x27c6),
    (0x27e6, 0x27ef),
    (0x2983, 0x2998),
    (0x29d8, 0x29db),
    (0x29fc, 0x29fd),
    (0x2e00, 0x2e4f),
    (0x3001, 0x3003),
    (0x3008, 0x3011),
    (0x3014, 0x301f),
    (0x3030, 0x3030),
    (0x303d, 0x303d),
    (0x30a0, 0x30a0),
    (0x30fb, 0x30fb),
    (0xfe10, 0xfe19),
    (0xfe30, 0xfe52),
    (0xfe54, 0xfe61),
    (0xfe63, 0xfe63),
    (0xfe68, 0xfe68),
    (0xfe6a, 0xfe6b),
    (0xff01, 0xff03),
    (0xff05, 0xff0a),
    (0xff0c, 0xff0f),
    (0xff1a, 0xff1b),
    (0xff1f, 0xff20),
    (0xff3b, 0xff3d),
    (0xff3f, 0xff3f),
    (0xff5b, 0xff5b),
    (0xff5d, 0xff5d),
    (0xff5f, 0xff65),
];

const SYMBOL: &[(u32, u32)] = &[
    (0xa2, 0xa6),
    (0xa8, 0xa9),
    (0xac, 0xac),
    (0xae, 0xb1),
    (0xb4, 0xb4),
    (0xb8, 0xb8),
    (0xd7, 0xd7),
    (0xf7, 0xf7),
    (0x2c2, 0x2c5),
    (0x2d2, 0x2df),
    (0x384, 0x385),
    (0x20a0, 0x20c0),
    (0x2100, 0x214f),
    (0x2190, 0x2307),
    (0x230c, 0x2328),
    (0x232b, 0x2426),
    (0x2440, 0x244a),
    (0x249c, 0x24e9),
    (0x2500, 0x2767),
    (0x2794, 0x27c4),
    (0x27c7, 0x27e5),
    (0x27f0, 0x2982),
    (0x2999, 0x29d7),
    (0x29dc, 0x29fb),
    (0x29fe, 0x2b73),
    (0x2b76, 0x2bff),
    (0x2ce5, 0x2cea),
    (0x2e80, 0x2fdf),
    (0x3004, 0x3004),
    (0x3012, 0x3013),
    (0x3020, 0x3020),
    (0x3036, 0x3037),
    (0x303e, 0x303f),
    (0x309b, 0x309c),
    (0x3190, 0x3191),
    (0x3196, 0x319f),
    (0x31c0, 0x31e3),
    (0x3200, 0x321e),
    (0x322a, 0x3247),
    (0x3250, 0x3250),
    (0x3260, 0x327f),
    (0x328a, 0x32b0),
    (0x32c0, 0x33ff),
    (0xfe62, 0xfe62),
    (0xfe64, 0xfe66),
    (0xfe69, 0xfe69),
    (0xff04, 0xff04),
    (0xff0b, 0xff0b),
    (0xff1c, 0xff1e),
    (0xff3e, 0xff3e),
    (0xff40, 0xff40),
    (0xff5c, 0xff5c),
    (0xff5e, 0xff5e),
    (0xffe0, 0xffee),
    (0x1d000, 0x1d24f),
    (0x1f000, 0x1faff),
];

fn is_mark(c: char) -> bool {
    in_ranges(c, MARKS)
}

impl Pred {
    pub(crate) fn matches(self, c: char) -> bool {
        match self {
            Pred::Word => {
                c.is_alphanumeric()
                    || c == '_'
                    || is_mark(c)
                    || matches!(
                        c,
                        '\u{200c}'
                            | '\u{200d}'
                            | '\u{203f}'
                            | '\u{2040}'
                            | '\u{2054}'
                            | '\u{fe33}'
                            | '\u{fe34}'
                            | '\u{fe4d}'..='\u{fe4f}' | '\u{ff3f}'
                    )
            }
            Pred::Digit => c.is_ascii_digit() || (!c.is_ascii() && c.is_numeric() && !in_ranges(c, OTHER_NUMBER)),
            Pred::Space => c.is_whitespace(),
            Pred::Letter => {
                c.is_alphabetic()
                    && !is_mark(c)
                    && !in_ranges(
                        c,
                        &[
                            (0x2160, 0x2188),
                            (0x3007, 0x3007),
                            (0x3021, 0x3029),
                            (0x3038, 0x303a),
                            (0x16ee, 0x16f0),
                            (0x345, 0x345),
                        ],
                    )
            }
            Pred::Upper => c.is_uppercase(),
            Pred::Lower => c.is_lowercase(),
            Pred::Number => c.is_numeric(),
            Pred::Alphabetic => c.is_alphabetic(),
            Pred::Punct => (c.is_ascii_punctuation() && !"$+<=>^`|~".contains(c)) || in_ranges(c, PUNCT),
            Pred::Symbol => (c.is_ascii() && "$+<=>^`|~".contains(c)) || in_ranges(c, SYMBOL),
            Pred::Separator => matches!(
                c,
                ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
                    ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}'
            ),
            Pred::Control => c.is_control(),
            Pred::Mark => is_mark(c),
        }
    }
}

impl Class {
    pub(crate) fn matches(&self, c: char) -> bool {
        match self {
            Class::Ranges(r) => {
                // Binary search over the sorted ranges.
                let i = r.partition_point(|&(_, hi)| hi < c);
                i < r.len() && r[i].0 <= c
            }
            Class::Pred(p) => p.matches(c),
            Class::Union(items) => items.iter().any(|i| i.matches(c)),
            Class::Not(inner) => !inner.matches(c),
            Class::And(a, b) => a.matches(c) && b.matches(c),
            Class::Minus(a, b) => a.matches(c) && !b.matches(c),
            Class::Xor(a, b) => a.matches(c) != b.matches(c),
        }
    }

    pub(crate) fn ranges(mut r: Vec<(char, char)>) -> Class {
        r.sort();
        let mut out: Vec<(char, char)> = Vec::with_capacity(r.len());
        for (lo, hi) in r {
            if let Some(last) = out.last_mut()
                && lo as u32 <= last.1 as u32 + 1
            {
                if hi > last.1 {
                    last.1 = hi;
                }
                continue;
            }
            out.push((lo, hi));
        }
        Class::Ranges(out)
    }

    pub(crate) fn single(c: char) -> Class {
        Class::Ranges(vec![(c, c)])
    }

    /// Unions pure-range parts into one sorted range list so the common case stays a binary search.
    pub(crate) fn union(items: Vec<Class>) -> Class {
        let mut ranges = Vec::new();
        let mut rest = Vec::new();
        for item in items {
            match item {
                Class::Ranges(r) => ranges.extend(r),
                Class::Union(inner) => match Class::union(inner) {
                    Class::Ranges(r) => ranges.extend(r),
                    Class::Union(parts) => {
                        for p in parts {
                            match p {
                                Class::Ranges(r) => ranges.extend(r),
                                other => rest.push(other),
                            }
                        }
                    }
                    other => rest.push(other),
                },
                other => rest.push(other),
            }
        }
        let merged = Class::ranges(ranges);
        if rest.is_empty() {
            return merged;
        }
        if !matches!(&merged, Class::Ranges(r) if r.is_empty()) {
            rest.insert(0, merged);
        }
        if rest.len() == 1 { rest.pop().unwrap_or(Class::Ranges(Vec::new())) } else { Class::Union(rest) }
    }

    pub(crate) fn negate(self) -> Class {
        match self {
            Class::Ranges(r) => {
                let mut out = Vec::new();
                let mut next: u32 = 0;
                for (lo, hi) in r {
                    if (lo as u32) > next {
                        push_range(&mut out, next, lo as u32 - 1);
                    }
                    next = hi as u32 + 1;
                }
                if next <= 0x10ffff {
                    push_range(&mut out, next, 0x10ffff);
                }
                Class::Ranges(out)
            }
            Class::Not(inner) => *inner,
            other => Class::Not(Box::new(other)),
        }
    }

    /// Adds the simple case variants of every character in range parts (`(?i)`).
    pub(crate) fn case_fold(self) -> Class {
        match self {
            Class::Ranges(r) => {
                let mut out = r.clone();
                for (lo, hi) in r {
                    // Current limit: ranges wider than 0x3000 characters are not folded, upgrade with a case-folding table if huge (?i) ranges must fold.
                    if hi as u32 - lo as u32 > 0x3000 {
                        continue;
                    }
                    for c in (lo as u32..=hi as u32).filter_map(char::from_u32) {
                        for v in case_variants(c) {
                            out.push((v, v));
                        }
                    }
                }
                Class::ranges(out)
            }
            Class::Union(items) => Class::union(items.into_iter().map(Class::case_fold).collect()),
            Class::Pred(Pred::Upper | Pred::Lower) => {
                Class::Union(vec![Class::Pred(Pred::Upper), Class::Pred(Pred::Lower)])
            }
            Class::Not(inner) => Class::Not(Box::new(inner.case_fold())),
            Class::And(a, b) => Class::And(Box::new(a.case_fold()), Box::new(b.case_fold())),
            Class::Minus(a, b) => Class::Minus(Box::new(a.case_fold()), Box::new(b.case_fold())),
            Class::Xor(a, b) => Class::Xor(Box::new(a.case_fold()), Box::new(b.case_fold())),
            other => other,
        }
    }

    /// Whether the class can only match ASCII, for the first-character filter.
    pub(crate) fn ascii_only(&self) -> bool {
        match self {
            Class::Ranges(r) => r.last().is_none_or(|&(_, hi)| hi.is_ascii()),
            Class::Union(items) => items.iter().all(Class::ascii_only),
            Class::And(a, b) => a.ascii_only() || b.ascii_only(),
            Class::Minus(a, _) => a.ascii_only(),
            _ => false,
        }
    }
}

fn push_range(out: &mut Vec<(char, char)>, lo: u32, hi: u32) {
    // Skip the surrogate gap, which holds no chars.
    let parts = [(lo, hi.min(0xd7ff)), (lo.max(0xe000), hi)];
    for (a, b) in parts {
        if a <= b
            && let (Some(a), Some(b)) = (char::from_u32(a), char::from_u32(b))
        {
            out.push((a, b));
        }
    }
}

/// Characters that are the same letter in another case, by simple (one-to-one) mappings.
pub(crate) fn case_variants(c: char) -> Vec<char> {
    let mut out = Vec::new();
    let mut add = |v: char| {
        if v != c && !out.contains(&v) {
            out.push(v);
        }
    };
    let mut lower = c.to_lowercase();
    if let (Some(l), None) = (lower.next(), lower.next()) {
        add(l);
        let mut up = l.to_uppercase();
        if let (Some(u), None) = (up.next(), up.next()) {
            add(u);
        }
    }
    let mut upper = c.to_uppercase();
    if let (Some(u), None) = (upper.next(), upper.next()) {
        add(u);
        let mut low = u.to_lowercase();
        if let (Some(l), None) = (low.next(), low.next()) {
            add(l);
        }
    }
    match c {
        'k' | 'K' => add('\u{212a}'),
        '\u{212a}' => {
            add('k');
            add('K');
        }
        's' | 'S' => add('\u{17f}'),
        '\u{17f}' => {
            add('s');
            add('S');
        }
        _ => {}
    }
    out
}

fn ascii(ranges: &[(u8, u8)]) -> Class {
    Class::ranges(ranges.iter().map(|&(a, b)| (a as char, b as char)).collect())
}

pub(crate) fn perl_digit(unicode: bool) -> Class {
    if unicode { Class::Pred(Pred::Digit) } else { ascii(&[(b'0', b'9')]) }
}

pub(crate) fn perl_space(unicode: bool) -> Class {
    if unicode { Class::Pred(Pred::Space) } else { ascii(&[(b'\t', b'\r'), (b' ', b' ')]) }
}

pub(crate) fn perl_word(unicode: bool) -> Class {
    if unicode { Class::Pred(Pred::Word) } else { ascii(&[(b'0', b'9'), (b'A', b'Z'), (b'_', b'_'), (b'a', b'z')]) }
}

pub(crate) fn posix(name: &str) -> Option<Class> {
    Some(match name {
        "alnum" => ascii(&[(b'0', b'9'), (b'A', b'Z'), (b'a', b'z')]),
        "alpha" => ascii(&[(b'A', b'Z'), (b'a', b'z')]),
        "ascii" => ascii(&[(0, 0x7f)]),
        "blank" => ascii(&[(b'\t', b'\t'), (b' ', b' ')]),
        "cntrl" => ascii(&[(0, 0x1f), (0x7f, 0x7f)]),
        "digit" => ascii(&[(b'0', b'9')]),
        "graph" => ascii(&[(b'!', b'~')]),
        "lower" => ascii(&[(b'a', b'z')]),
        "print" => ascii(&[(b' ', b'~')]),
        "punct" => ascii(&[(b'!', b'/'), (b':', b'@'), (b'[', b'`'), (b'{', b'~')]),
        "space" => ascii(&[(b'\t', b'\r'), (b' ', b' ')]),
        "upper" => ascii(&[(b'A', b'Z')]),
        "word" => ascii(&[(b'0', b'9'), (b'A', b'Z'), (b'_', b'_'), (b'a', b'z')]),
        "xdigit" => ascii(&[(b'0', b'9'), (b'A', b'F'), (b'a', b'f')]),
        _ => return None,
    })
}

fn blocks(r: &[(u32, u32)]) -> Class {
    Class::ranges(r.iter().filter_map(|&(a, b)| Some((char::from_u32(a)?, char::from_u32(b)?))).collect())
}

/// Looks up `\p{name}`; names compare case-insensitively, ignoring spaces, `_` and `-`, and `gc=`/`sc=` prefixes.
/// Current limit: scripts are approximated by their main Unicode blocks, upgrade with the Scripts table if exact script membership matters.
pub(crate) fn unicode(name: &str) -> Option<Class> {
    let full: String = name.chars().filter(|c| !matches!(c, ' ' | '_' | '-')).collect::<String>().to_ascii_lowercase();
    let key = full.rsplit_once('=').map_or(full.as_str(), |(_, v)| v);
    Some(match key {
        "l" | "letter" | "l&" | "lc" | "casedletter" => Class::Pred(Pred::Letter),
        "lu" | "uppercaseletter" => Class::Pred(Pred::Upper),
        "ll" | "lowercaseletter" => Class::Pred(Pred::Lower),
        "uppercase" | "upper" => Class::Pred(Pred::Upper),
        "lowercase" | "lower" => Class::Pred(Pred::Lower),
        "n" | "number" => Class::Pred(Pred::Number),
        "nd" | "decimalnumber" | "digit" => Class::Pred(Pred::Digit),
        "p" | "punctuation" | "punct" => Class::Pred(Pred::Punct),
        "s" | "symbol" => Class::Pred(Pred::Symbol),
        "z" | "separator" | "zs" | "spaceseparator" => Class::Pred(Pred::Separator),
        "c" | "other" | "cc" | "control" | "cntrl" => Class::Pred(Pred::Control),
        "m" | "mark" | "combiningmark" | "mn" | "nonspacingmark" => Class::Pred(Pred::Mark),
        "alphabetic" | "alpha" => Class::Pred(Pred::Alphabetic),
        "whitespace" | "wspace" | "space" => Class::Pred(Pred::Space),
        "word" | "w" => Class::Pred(Pred::Word),
        "any" => blocks(&[(0, 0x10ffff)]),
        "ascii" => blocks(&[(0, 0x7f)]),
        "greek" | "grek" => blocks(&[(0x370, 0x3ff), (0x1f00, 0x1fff)]),
        "latin" | "latn" => blocks(&[
            (0x41, 0x5a),
            (0x61, 0x7a),
            (0xaa, 0xaa),
            (0xba, 0xba),
            (0xc0, 0xd6),
            (0xd8, 0xf6),
            (0xf8, 0x24f),
            (0x1e00, 0x1eff),
            (0x2c60, 0x2c7f),
            (0xa720, 0xa7ff),
            (0xff21, 0xff3a),
            (0xff41, 0xff5a),
        ]),
        "cyrillic" | "cyrl" => blocks(&[(0x400, 0x52f), (0x1c80, 0x1c8f), (0x2de0, 0x2dff), (0xa640, 0xa69f)]),
        "han" | "hani" => blocks(&[
            (0x2e80, 0x2fdf),
            (0x3005, 0x3005),
            (0x3007, 0x3007),
            (0x3021, 0x3029),
            (0x3038, 0x303b),
            (0x3400, 0x4dbf),
            (0x4e00, 0x9fff),
            (0xf900, 0xfaff),
            (0x20000, 0x2fa1f),
        ]),
        "hiragana" | "hira" => blocks(&[(0x3041, 0x309f)]),
        "katakana" | "kana" => blocks(&[(0x30a0, 0x30ff), (0x31f0, 0x31ff), (0xff66, 0xff9f)]),
        "hangul" | "hang" => blocks(&[(0x1100, 0x11ff), (0x3130, 0x318f), (0xac00, 0xd7af)]),
        "arabic" | "arab" => {
            blocks(&[(0x600, 0x6ff), (0x750, 0x77f), (0x8a0, 0x8ff), (0xfb50, 0xfdff), (0xfe70, 0xfeff)])
        }
        "hebrew" | "hebr" => blocks(&[(0x591, 0x5f4), (0xfb1d, 0xfb4f)]),
        "thai" => blocks(&[(0xe01, 0xe5b)]),
        "devanagari" | "deva" => blocks(&[(0x900, 0x97f)]),
        _ => return None,
    })
}
