# url (own)

Our own WHATWG URL parser, replacing the `url` crate. No dependencies.

## Mirrored API
- `Url`: `parse`, `parse_with_params`, `join`, `options().base_url(..).parse(..)`, `as_str`, `into_string`, `scheme`,
  `is_special`, `has_authority`, `authority`, `cannot_be_a_base`, `username`, `password`, `has_host`, `host_str`,
  `host`, `domain`, `port`, `port_or_known_default`, `path`, `path_segments`, `query`, `query_pairs`, `fragment`,
  `origin`, `to_file_path`, `from_file_path`, `from_directory_path`
- Setters: `set_fragment`, `set_query`, `set_path`, `set_port`, `set_host`, `set_ip_host`, `set_username`,
  `set_password`, `set_scheme`, `query_pairs_mut` (written back on drop/finish), `path_segments_mut`
  (`clear`, `pop`, `pop_if_empty`, `push`, `extend`)
- `Display`, `Debug`, `FromStr`, `TryFrom<&str>`, `AsRef<str>`, `Eq`/`Ord`/`Hash` by serialization, `String: From<Url>`
- `Host<S>` (`Domain`, `Ipv4`, `Ipv6`, `parse`, `parse_opaque`, `to_owned`, `Display`), `Origin`
  (`Tuple`/`Opaque`, `ascii_serialization`, `unicode_serialization`, `is_tuple`), `ParseError`
- `form_urlencoded`: `parse` (+ `into_owned`), `byte_serialize`, `Serializer` (`new`, `for_suffix`, `append_pair`,
  `append_key_only`, `extend_pairs`, `extend_keys_only`, `clear`, `finish`), `Target`
- Parsing: special and non-special schemes, relative references, userinfo, ports with default removal, WHATWG
  IPv4 forms (hex, octal, short), IPv6 with compression, IDNA via Punycode, dot-segment removal (incl. `%2e`),
  WHATWG percent-encode sets, `file:` hosts and drive letters

## Known gaps
- IDNA maps with Unicode lowercasing plus a few UTS #46 rules, no full mapping table, NFC or bidi checks.
- Some `file:` drive-letter `..` quirks of the spec, `SyntaxViolation` callbacks, `encoding_override`,
  `Position` indexing, `make_relative`, `socket_addrs` and serde support are missing.
