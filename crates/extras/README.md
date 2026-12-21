# extras

The foundation the Cascade repositories share. It has no AI in it and depends on no other crate of this repository.

| Module | What it holds |
| --- | --- |
| `fs` | Cascade's data folder (`CASCADE_HOME`, else the platform's data folder), atomic writes that keep the previous version, reading a file back from that version when the current one is damaged, and a small cache of parsed files that notices changes on disk |
| `vault` | The sealed key store (a master key protected with Windows data protection, or in an owner-only file elsewhere), sealing and opening data with ChaCha20-Poly1305, Argon2id-protected recovery files, key rotation, encrypted append-only logs, and encryption at rest for whole folders (`vault::at_rest`) |
| `encoding` | Standard and URL-safe base64 |
| `languages` | The languages Cascade translates between |
| `password` | Generated passwords and a strength label |
| `zip` | A small, bounded ZIP reader |
| `profile` | Profile folders: replaced interface files, interface mods, feature defaults and prompts, read by both apps |

The network stack lives in its own repository, Netwrd.

Used by: the inference engine (data folder), the network stack, SE and the browser (vault), Cascade Studio (encryption at rest)
and the harness (all of it).

## License

BSD 3-Clause; see [NOTICE.md](NOTICE.md).