# lopdf (Cascade's own)

A drop-in for the part of `lopdf` 0.45 the workspace uses (Studio's PDF app, the harness document reader and its
tests), with no outside crates. Flate encoding and decoding come from `own/zip`.

## Mirrored API

- `Document`: `new`, `with_version`, `load`, `load_from`, `load_mem`, `objects`, `trailer`, `max_id`, `version`,
  `encryption_state`, `is_encrypted`, `get_object(_mut)`, `get_dictionary(_mut)`, `dereference`, `catalog`,
  `new_object_id`, `add_object`, `set_object`, `delete_object`, `get_pages`, `get_page_content(s)`,
  `get_page_images`, `extract_text`, `extract_text_chunks`, `extract_text_chunks_with_limit`,
  `renumber_objects(_with)`, `prune_objects`, `compress`, `decompress`, `save`, `save_to`.
- `Object` (all variants, `as_*` accessors, `string_literal`, `From` for numbers, bools, `&str`/`String` as
  names, arrays, dictionaries, streams and ids), `Dictionary` (ordered; `get`, `set`, `has`, `remove`, `iter`,
  `type_name`), `Stream` (`new`, `filters`, `decompressed_content`, `compress`), `StringFormat`, `ObjectId`,
  `dictionary!`.
- `content::{Content, Operation}` with `encode` and `decode`; `xobject::PdfImage`; `Error`, `Result`.

## How it reads

The xref chain (tables, xref streams, hybrid files, incremental updates) is followed from `startxref`; objects in
object streams are unpacked; streams with an indirect `/Length` are re-cut. If the chain is broken, every
`n g obj` in the file is scanned instead. Filters: Flate and LZW (with PNG/TIFF predictors), ASCIIHex, ASCII85,
RunLength; image codecs stay encoded.

## Known gaps

- No decryption: encrypted files load, `is_encrypted()` is true and `encryption_state` stays `None`, so callers
  report them as password protected even when the user password is empty.
- Text extraction reads ToUnicode CMaps, WinAnsi/MacRoman/Differences encodings and line moves; it does not
  descend into form XObjects or use font widths for spacing.
- Saving writes a classic xref table (no object or xref streams); no bookmarks, outlines, forms or incremental save.
