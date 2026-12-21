# packzip

A drop-in for the part of the `zip` crate the workspace uses, with no outside crates: my own DEFLATE encoder
(LZ77 over hash chains, dynamic Huffman blocks, levels 0 to 9) and decoder, and CRC-32. `deflate`/`inflate` here can later back an own flate2.

## Mirrored API

- `ZipWriter` (`new`, `start_file`, `add_directory`, `set_comment`, `finish`, `Write`).
- `write::FileOptions` / `write::SimpleFileOptions` (`compression_method`, `compression_level`,
  `last_modified_time`, `unix_permissions`, `large_file`).
- `ZipArchive` (`new`, `len`, `by_index`, `by_name`, `file_names`, `index_for_name`, `name_for_index`, `comment`,
  `extract`, `into_inner`) and `read::ZipFile` (`name`, `enclosed_name`, `size`, `compressed_size`, `compression`,
  `last_modified`, `is_dir`, `is_file`, `unix_mode`, `crc32`, `Read`).
- `CompressionMethod` (`Stored`, `Deflated`), `DateTime`, `result::{ZipError, ZipResult}`.
- Extras: `deflate::deflate`, `inflate::inflate`, `crc32`, `Crc32`.

## Known gaps

- Entries are held in memory: written ones until the next entry starts, read ones decoded whole on open.
- No encryption (ZipCrypto, AES), no bzip2/zstd/lzma, no append mode (`new_append`), no raw copy between archives.
