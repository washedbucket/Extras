# encoding.rs

Base64 in its standard and URL-safe forms.

## Speed

- Encoding reads eight input bytes at a time and writes two characters per table lookup.
- Decoding places each character's six bits with its own table (`PLACED`), so four lookups joined with OR give three
  bytes. An invalid character sets the lowest bit, which is checked once at the end.
- Whitespace is only looked for after a first decode fails.
