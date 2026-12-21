//! Text extraction: page content operations decoded through each font's ToUnicode map or simple encoding, with
//! line breaks where the text position moves to a new line.

use crate::content::Content;
use crate::{Dictionary, Document, Error, Object, ObjectId, Result};
use std::collections::HashMap;

/// How one font's codes become text.
struct FontMap {
    /// Code lengths in bytes the font uses (from the CMap's codespace ranges).
    widths: Vec<usize>,
    unicode: HashMap<(usize, u32), String>,
    simple: Option<[char; 256]>,
}

impl FontMap {
    fn decode(&self, bytes: &[u8], out: &mut String) {
        let mut i = 0;
        while i < bytes.len() {
            let mut done = false;
            for &w in &self.widths {
                if i + w > bytes.len() {
                    continue;
                }
                let code = bytes[i..i + w].iter().fold(0u32, |a, &b| a << 8 | b as u32);
                if let Some(s) = self.unicode.get(&(w, code)) {
                    out.push_str(s);
                    i += w;
                    done = true;
                    break;
                }
            }
            if done {
                continue;
            }
            match &self.simple {
                Some(table) => {
                    let c = table[bytes[i] as usize];
                    if c != '\0' {
                        out.push(c);
                    }
                    i += 1;
                }
                // A composite font without a usable map: skip one code of the narrowest width.
                None => i += self.widths.first().copied().unwrap_or(1).max(1),
            }
        }
    }
}

const WIN_ANSI_HIGH: [char; 32] = [
    '€', '\0', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\0', 'Ž', '\0', '\0', '‘', '’', '“', '”', '•',
    '–', '—', '˜', '™', 'š', '›', 'œ', '\0', 'ž', 'Ÿ',
];

fn win_ansi() -> [char; 256] {
    let mut t = ['\0'; 256];
    for (i, slot) in t.iter_mut().enumerate() {
        *slot = match i {
            0x80..=0x9f => WIN_ANSI_HIGH[i - 0x80],
            0x09 | 0x0a | 0x0d | 0x20..=0x7e | 0xa0..=0xff => char::from(i as u8),
            _ => '\0',
        };
    }
    t
}

fn mac_roman() -> [char; 256] {
    const HIGH: &str = "ÄÅÇÉÑÖÜáàâäãåçéèêëíìîïñóòôöõúùûü†°¢£§•¶ß®©™´¨≠ÆØ∞±≤≥¥µ∂∑∏π∫ªºΩæø¿¡¬√ƒ≈∆«»… ÀÃÕŒœ–—“”‘’÷◊ÿŸ⁄€‹›ﬁﬂ‡·‚„‰ÂÊÁËÈÍÎÏÌÓÔ\u{f8ff}ÒÚÛÙıˆ˜¯˘˙˚¸˝˛ˇ";
    let mut t = win_ansi();
    for (i, c) in HIGH.chars().enumerate().take(128) {
        t[0x80 + i] = c;
    }
    t
}

/// Unicode for the glyph names that appear in /Differences in practice.
fn glyph(name: &[u8]) -> Option<char> {
    let n = std::str::from_utf8(name).ok()?;
    if n.len() == 1 {
        return n.chars().next();
    }
    if let Some(hex) = n.strip_prefix("uni").filter(|h| h.len() == 4) {
        return u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
    }
    if let Some(hex) = n.strip_prefix('u').filter(|h| (4..=6).contains(&h.len()))
        && let Ok(v) = u32::from_str_radix(hex, 16)
    {
        return char::from_u32(v);
    }
    Some(match n {
        "space" => ' ',
        "exclam" => '!',
        "quotedbl" => '"',
        "numbersign" => '#',
        "dollar" => '$',
        "percent" => '%',
        "ampersand" => '&',
        "quotesingle" => '\'',
        "quoteright" => '’',
        "quoteleft" => '‘',
        "parenleft" => '(',
        "parenright" => ')',
        "asterisk" => '*',
        "plus" => '+',
        "comma" => ',',
        "hyphen" | "minus" => '-',
        "period" => '.',
        "slash" => '/',
        "zero" => '0',
        "one" => '1',
        "two" => '2',
        "three" => '3',
        "four" => '4',
        "five" => '5',
        "six" => '6',
        "seven" => '7',
        "eight" => '8',
        "nine" => '9',
        "colon" => ':',
        "semicolon" => ';',
        "less" => '<',
        "equal" => '=',
        "greater" => '>',
        "question" => '?',
        "at" => '@',
        "bracketleft" => '[',
        "backslash" => '\\',
        "bracketright" => ']',
        "asciicircum" => '^',
        "underscore" => '_',
        "grave" => '`',
        "braceleft" => '{',
        "bar" => '|',
        "braceright" => '}',
        "asciitilde" => '~',
        "bullet" => '•',
        "endash" => '–',
        "emdash" => '—',
        "quotedblleft" => '“',
        "quotedblright" => '”',
        "quotesinglbase" => '‚',
        "quotedblbase" => '„',
        "ellipsis" => '…',
        "fi" => 'ﬁ',
        "fl" => 'ﬂ',
        "dagger" => '†',
        "daggerdbl" => '‡',
        "degree" => '°',
        "copyright" => '©',
        "registered" => '®',
        "trademark" => '™',
        "section" => '§',
        "paragraph" => '¶',
        "Euro" => '€',
        "sterling" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "eacute" => 'é',
        "egrave" => 'è',
        "agrave" => 'à',
        "ccedilla" => 'ç',
        "udieresis" => 'ü',
        "odieresis" => 'ö',
        "adieresis" => 'ä',
        "germandbls" => 'ß',
        "nbspace" => '\u{a0}',
        _ => return None,
    })
}

fn hex_code(s: &[u8]) -> u32 {
    s.iter().fold(0u32, |a, &b| a << 8 | b as u32)
}

fn utf16(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)])).collect();
    String::from_utf16_lossy(&units)
}

/// Reads codespace ranges, bfchar and bfrange from a ToUnicode CMap.
fn parse_cmap(data: &[u8], map: &mut FontMap) {
    let Ok(content) = Content::decode(data) else { return };
    let mut widths = Vec::new();
    for op in &content.operations {
        let strings: Vec<&[u8]> = op.operands.iter().filter_map(|o| o.as_str().ok()).collect();
        match op.operator.as_str() {
            "endcodespacerange" => {
                for pair in strings.chunks(2) {
                    widths.push(pair[0].len());
                }
            }
            "endbfchar" => {
                for pair in op.operands.chunks(2) {
                    if let (Ok(src), Some(Ok(dst))) = (pair[0].as_str(), pair.get(1).map(Object::as_str)) {
                        map.unicode.insert((src.len(), hex_code(src)), utf16(dst));
                    }
                }
            }
            "endbfrange" => {
                for triple in op.operands.chunks(3) {
                    let (Ok(lo), Some(Ok(hi))) = (triple[0].as_str(), triple.get(1).map(Object::as_str)) else {
                        continue;
                    };
                    let (lo_c, hi_c) = (hex_code(lo), hex_code(hi));
                    if hi_c < lo_c || hi_c - lo_c > 0xffff {
                        continue;
                    }
                    match triple.get(2) {
                        Some(Object::String(dst, _)) => {
                            let base = utf16(dst);
                            let mut chars: Vec<char> = base.chars().collect();
                            for code in lo_c..=hi_c {
                                map.unicode.insert((lo.len(), code), chars.iter().collect());
                                if let Some(last) = chars.last_mut() {
                                    *last = char::from_u32(*last as u32 + 1).unwrap_or(*last);
                                }
                            }
                        }
                        Some(Object::Array(list)) => {
                            for (k, d) in list.iter().enumerate() {
                                if let Ok(d) = d.as_str() {
                                    map.unicode.insert((lo.len(), lo_c + k as u32), utf16(d));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    widths.sort_unstable();
    widths.dedup();
    if !widths.is_empty() {
        map.widths = widths;
    }
}

impl Document {
    fn font_map(&self, font: &Dictionary) -> FontMap {
        let composite = font.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Type0");
        let mut map = FontMap { widths: vec![if composite { 2 } else { 1 }], unicode: HashMap::new(), simple: None };
        if let Ok((_, Object::Stream(s))) = font.get(b"ToUnicode").and_then(|t| self.dereference(t))
            && let Ok(data) = s.decompressed_content()
        {
            parse_cmap(&data, &mut map);
        }
        if !composite {
            let encoding = font.get(b"Encoding").ok().and_then(|e| self.dereference(e).ok()).map(|(_, e)| e);
            let base = |name: &[u8]| if name == b"MacRomanEncoding" { mac_roman() } else { win_ansi() };
            let mut table = match encoding {
                Some(Object::Name(n)) => base(n),
                Some(Object::Dictionary(d)) => {
                    d.get(b"BaseEncoding").and_then(Object::as_name).map(base).unwrap_or_else(|_| win_ansi())
                }
                _ => win_ansi(),
            };
            if let Some(Object::Dictionary(d)) = encoding
                && let Ok(diff) = d.get(b"Differences").and_then(Object::as_array)
            {
                let mut code = 0usize;
                for item in diff {
                    match item {
                        Object::Integer(i) => code = (*i).clamp(0, 255) as usize,
                        Object::Name(n) => {
                            if code < 256
                                && let Some(c) = glyph(n)
                            {
                                table[code] = c;
                            }
                            code += 1;
                        }
                        _ => {}
                    }
                }
            }
            map.simple = Some(table);
        }
        map
    }

    fn page_text(&self, page: ObjectId, limit: usize) -> Result<String> {
        let data = self.page_content_limited(page, limit)?;
        let content = Content::decode(&data).map_err(|_| Error::ContentDecode)?;
        let fonts: HashMap<Vec<u8>, FontMap> = self
            .inherited(page, b"Resources")
            .and_then(|r| r.as_dict().ok())
            .and_then(|r| r.get(b"Font").ok())
            .and_then(|f| self.dereference(f).ok())
            .and_then(|(_, f)| f.as_dict().ok())
            .map(|fonts| {
                fonts
                    .iter()
                    .filter_map(|(name, f)| {
                        Some((name.clone(), self.font_map(self.dereference(f).ok()?.1.as_dict().ok()?)))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let fallback = FontMap { widths: vec![1], unicode: HashMap::new(), simple: Some(win_ansi()) };
        let mut font = &fallback;
        let mut out = String::new();
        let mut line_y: Option<f32> = None;
        let newline = |out: &mut String| {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
        };
        for op in &content.operations {
            let nums: Vec<f32> = op.operands.iter().filter_map(|o| o.as_float().ok()).collect();
            match op.operator.as_str() {
                "Tf" => {
                    if let Some(name) = op.operands.first().and_then(|n| n.as_name().ok()) {
                        font = fonts.get(name).unwrap_or(&fallback);
                    }
                }
                "BT" => line_y = None,
                "ET" => newline(&mut out),
                "Td" | "TD" => {
                    if nums.get(1).is_some_and(|ty| ty.abs() > 0.01) {
                        newline(&mut out);
                    } else if nums.first().is_some_and(|tx| *tx > 0.0) && !out.ends_with([' ', '\n']) && !out.is_empty()
                    {
                        out.push(' ');
                    }
                }
                "T*" => newline(&mut out),
                "Tm" => {
                    let y = nums.get(5).copied();
                    if line_y.is_some() && y != line_y {
                        newline(&mut out);
                    }
                    line_y = y;
                }
                "Tj" => {
                    if let Some(Ok(s)) = op.operands.first().map(Object::as_str) {
                        font.decode(s, &mut out);
                    }
                }
                "'" | "\"" => {
                    newline(&mut out);
                    if let Some(Ok(s)) = op.operands.last().map(Object::as_str) {
                        font.decode(s, &mut out);
                    }
                }
                "TJ" => {
                    if let Some(Ok(items)) = op.operands.first().map(Object::as_array) {
                        for item in items {
                            match item {
                                Object::String(s, _) => font.decode(s, &mut out),
                                // A large leftward gap (in thousandths of an em) separates words.
                                other => {
                                    if other.as_float().is_ok_and(|n| n < -180.0) && !out.ends_with([' ', '\n']) {
                                        out.push(' ');
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// The text of the given pages (numbered from 1), one after the other.
    pub fn extract_text(&self, page_numbers: &[u32]) -> Result<String> {
        let mut out = String::new();
        for chunk in self.extract_text_chunks(page_numbers) {
            out.push_str(&chunk?);
        }
        Ok(out)
    }

    pub fn extract_text_chunks(&self, page_numbers: &[u32]) -> Vec<Result<String>> {
        self.extract_text_chunks_with_limit(page_numbers, usize::MAX)
    }

    /// Like `extract_text_chunks`, decoding at most `limit` bytes of content stream per page.
    pub fn extract_text_chunks_with_limit(&self, page_numbers: &[u32], limit: usize) -> Vec<Result<String>> {
        let pages = self.get_pages();
        page_numbers
            .iter()
            .map(|n| pages.get(n).ok_or(Error::PageNumberNotFound(*n)).and_then(|id| self.page_text(*id, limit)))
            .collect()
    }
}
