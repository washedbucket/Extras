# log (own)

The macros `log!`, `error!`, `warn!`, `info!`, `debug!`, `trace!` and the `Level` enum.

## Known gaps

- Messages are checked and dropped: no logger, no `set_logger`, no `Log` trait, no `target:` or key-value forms.
