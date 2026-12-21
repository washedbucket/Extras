# portable-pty (Cascade's own)

A drop-in for the part of `portable-pty` 0.9 the workspace uses, with no outside crates. Unix uses openpty with a new
session per child; Windows uses ConPTY. All FFI is my own. The library name is `portable_pty`, as upstream.

## Mirrored API

- `native_pty_system`, `NativePtySystem`, `PtySystem::openpty`, `PtyPair`, `PtySize`.
- `MasterPty` (`resize`, `get_size`, `try_clone_reader`, `take_writer`, `process_group_leader`, `as_raw_fd`).
- `SlavePty::spawn_command`.
- `CommandBuilder` (`new`, `new_default_prog`, `from_argv`, `arg`, `args`, `env`, `env_remove`, `env_clear`,
  `get_env`, `cwd`, `clear_cwd`, `get_argv`, `iter_full_env_as_str`).
- `Child` (`try_wait`, `wait`, `process_id`, `as_raw_handle`), `ChildKiller`, `ExitStatus`.

## Known gaps

- Errors are `std::io::Error` (upstream uses `anyhow::Error`); both format the same.
- No serial port backend, no `PtySystemSelection`.
- Unix `Child::wait` polls every 20 ms so a cloned killer can still reach the child.
