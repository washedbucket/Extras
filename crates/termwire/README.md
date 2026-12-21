# crossterm (Cascade's own)

A drop-in for the part of `crossterm` 0.29 the workspace uses, with no outside crates. Unix uses termios, ioctl and
poll (plus a SIGWINCH self-pipe for resizes); Windows uses the console API with virtual terminal sequences.

## Mirrored API

- `terminal`: `enable_raw_mode`, `disable_raw_mode`, `is_raw_mode_enabled`, `size`, `window_size`,
  `EnterAlternateScreen`, `LeaveAlternateScreen`, `Clear`/`ClearType`, `ScrollUp`, `ScrollDown`, `SetTitle`,
  `EnableLineWrap`, `DisableLineWrap`, `BeginSynchronizedUpdate`, `EndSynchronizedUpdate`.
- `cursor`: `MoveTo`, `MoveUp/Down/Left/Right`, `MoveToColumn`, `MoveToNextLine`, `MoveToPreviousLine`, `Hide`,
  `Show`, `SavePosition`, `RestorePosition`, `SetCursorStyle`, `position`.
- `style`: `Color`, `Colors`, `Attribute`, `SetForegroundColor`, `SetBackgroundColor`, `SetColors`, `SetAttribute`,
  `ResetColor`, `Print`.
- `event`: `poll`, `read`, `Event`, `KeyEvent`, `KeyCode`, `KeyModifiers`, `KeyEventKind`, `KeyEventState`,
  `MouseEvent`, `EnableMouseCapture`, `EnableBracketedPaste`, `EnableFocusChange` and their `Disable*`.
- `Command`, `QueueableCommand`, `ExecutableCommand`, `execute!`, `queue!`.

## Known gaps

- Unix key parsing covers xterm/VT sequences, SGR mouse, bracketed paste and the kitty `CSI u` form; it does not
  enable the kitty protocol's release events, so every key is a `Press`.
- Windows reads keys and resizes only (no mouse, focus or paste events) and needs a console with virtual terminal
  support (Windows 10 and later).
- Not mirrored: `event::EventStream` (async), `PushKeyboardEnhancementFlags`, `supports_keyboard_enhancement`.
