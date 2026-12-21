//! Generated passwords and a rough strength label for saved ones.

use crate::zeroize::Zeroizing;
use anyhow::Result;

/// A random password of `length` characters (8 to 128) from letters and digits that are hard to confuse, with symbols
/// when asked. Passwords of 12 or more characters are drawn again until they are not rated weak.
pub fn generate_password(length: usize, symbols: bool) -> Result<Zeroizing<String>> {
    let length = length.clamp(8, 128);
    let letters = "abcdefghijkmnopqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let marks = "!#$%&*+-=?@^_~";
    let alphabet: Vec<char> =
        if symbols { format!("{letters}{marks}").chars().collect() } else { letters.chars().collect() };
    loop {
        let mut out = Zeroizing::new(String::with_capacity(length));
        while out.chars().count() < length {
            for byte in crate::vault::random_bytes::<32>()? {
                let limit = 256 - 256 % alphabet.len();
                if (byte as usize) < limit && out.chars().count() < length {
                    out.push(alphabet[byte as usize % alphabet.len()]);
                }
            }
        }
        if strength(&out) != "weak" || length < 12 {
            return Ok(out);
        }
    }
}

/// "strong", "good" or "weak", from the length and how many kinds of characters a password mixes.
pub fn strength(password: &str) -> &'static str {
    let kinds = [
        password.chars().any(|c| c.is_ascii_lowercase()),
        password.chars().any(|c| c.is_ascii_uppercase()),
        password.chars().any(|c| c.is_ascii_digit()),
        password.chars().any(|c| !c.is_ascii_alphanumeric()),
    ]
    .iter()
    .filter(|k| **k)
    .count();
    match (password.chars().count(), kinds) {
        (n, k) if n >= 16 && k >= 3 => "strong",
        (n, k) if n >= 12 && k >= 2 => "good",
        _ => "weak",
    }
}
