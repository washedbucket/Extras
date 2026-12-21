//! Input events: keys, resizes, focus and paste. `poll` waits up to a timeout, `read` blocks; both share one queue.

use std::collections::VecDeque;
use std::fmt;
use std::io;
use std::ops::{BitAnd, BitOr, BitOrAssign};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Modifier keys held during a key press.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct KeyModifiers(u8);

impl KeyModifiers {
    pub const NONE: KeyModifiers = KeyModifiers(0);
    pub const SHIFT: KeyModifiers = KeyModifiers(1);
    pub const CONTROL: KeyModifiers = KeyModifiers(2);
    pub const ALT: KeyModifiers = KeyModifiers(4);
    pub const SUPER: KeyModifiers = KeyModifiers(8);
    pub const HYPER: KeyModifiers = KeyModifiers(16);
    pub const META: KeyModifiers = KeyModifiers(32);

    pub const fn empty() -> Self {
        KeyModifiers(0)
    }

    pub const fn bits(&self) -> u8 {
        self.0
    }

    pub const fn contains(&self, other: KeyModifiers) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn intersects(&self, other: KeyModifiers) -> bool {
        self.0 & other.0 != 0
    }

    pub const fn is_empty(&self) -> bool {
        self.0 == 0
    }

    pub fn insert(&mut self, other: KeyModifiers) {
        self.0 |= other.0;
    }

    pub fn remove(&mut self, other: KeyModifiers) {
        self.0 &= !other.0;
    }
}

impl BitOr for KeyModifiers {
    type Output = Self;
    fn bitor(self, o: Self) -> Self {
        KeyModifiers(self.0 | o.0)
    }
}

impl BitOrAssign for KeyModifiers {
    fn bitor_assign(&mut self, o: Self) {
        self.0 |= o.0;
    }
}

impl BitAnd for KeyModifiers {
    type Output = Self;
    fn bitand(self, o: Self) -> Self {
        KeyModifiers(self.0 & o.0)
    }
}

impl std::ops::Sub for KeyModifiers {
    type Output = Self;
    fn sub(self, o: Self) -> Self {
        KeyModifiers(self.0 & !o.0)
    }
}

impl fmt::Debug for KeyModifiers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = [(1, "SHIFT"), (2, "CONTROL"), (4, "ALT"), (8, "SUPER"), (16, "HYPER"), (32, "META")];
        let set: Vec<&str> = names.iter().filter(|(b, _)| self.0 & b != 0).map(|(_, n)| *n).collect();
        write!(f, "KeyModifiers({})", if set.is_empty() { "NONE".to_string() } else { set.join(" | ") })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyEventKind {
    Press,
    Repeat,
    Release,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Debug)]
pub struct KeyEventState(u8);

impl KeyEventState {
    pub const NONE: KeyEventState = KeyEventState(0);
    pub const KEYPAD: KeyEventState = KeyEventState(1);
    pub const CAPS_LOCK: KeyEventState = KeyEventState(2);
    pub const NUM_LOCK: KeyEventState = KeyEventState(4);

    pub const fn empty() -> Self {
        KeyEventState(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum KeyCode {
    Backspace,
    Enter,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Tab,
    BackTab,
    Delete,
    Insert,
    F(u8),
    Char(char),
    Null,
    Esc,
    CapsLock,
    ScrollLock,
    NumLock,
    PrintScreen,
    Pause,
    Menu,
    KeypadBegin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyEvent {
    pub code: KeyCode,
    pub modifiers: KeyModifiers,
    pub kind: KeyEventKind,
    pub state: KeyEventState,
}

impl KeyEvent {
    pub const fn new(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent { code, modifiers, kind: KeyEventKind::Press, state: KeyEventState::empty() }
    }

    pub const fn new_with_kind(code: KeyCode, modifiers: KeyModifiers, kind: KeyEventKind) -> KeyEvent {
        KeyEvent { code, modifiers, kind, state: KeyEventState::empty() }
    }

    pub fn is_press(&self) -> bool {
        self.kind == KeyEventKind::Press
    }
}

impl From<KeyCode> for KeyEvent {
    fn from(code: KeyCode) -> Self {
        KeyEvent::new(code, KeyModifiers::NONE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MouseEventKind {
    Down(MouseButton),
    Up(MouseButton),
    Drag(MouseButton),
    Moved,
    ScrollDown,
    ScrollUp,
    ScrollLeft,
    ScrollRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MouseEvent {
    pub kind: MouseEventKind,
    pub column: u16,
    pub row: u16,
    pub modifiers: KeyModifiers,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Event {
    FocusGained,
    FocusLost,
    Key(KeyEvent),
    Mouse(MouseEvent),
    Paste(String),
    Resize(u16, u16),
}

impl Event {
    pub fn as_key_press_event(&self) -> Option<KeyEvent> {
        match self {
            Event::Key(k) if k.kind == KeyEventKind::Press => Some(*k),
            _ => None,
        }
    }
}

static QUEUE: Mutex<VecDeque<Event>> = Mutex::new(VecDeque::new());

fn queue() -> std::sync::MutexGuard<'static, VecDeque<Event>> {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether an event is ready within `timeout`.
pub fn poll(timeout: Duration) -> io::Result<bool> {
    let deadline = Instant::now() + timeout;
    loop {
        if !queue().is_empty() {
            return Ok(true);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let events = crate::sys::read_events(Some(left))?;
        let got = !events.is_empty();
        queue().extend(events);
        if got {
            return Ok(true);
        }
        if left.is_zero() || Instant::now() >= deadline {
            return Ok(false);
        }
    }
}

/// Waits for the next event.
pub fn read() -> io::Result<Event> {
    loop {
        if let Some(e) = queue().pop_front() {
            return Ok(e);
        }
        let events = crate::sys::read_events(None)?;
        queue().extend(events);
    }
}

// Mouse, focus and paste reporting toggles.
macro_rules! plain {
    ($($name:ident $seq:literal),*) => {$(
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $name;
        impl crate::Command for $name {
            fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
                f.write_str($seq)
            }
        }
    )*};
}

plain!(
    DisableMouseCapture "\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l",
    EnableFocusChange "\x1b[?1004h",
    DisableFocusChange "\x1b[?1004l",
    EnableBracketedPaste "\x1b[?2004h",
    DisableBracketedPaste "\x1b[?2004l"
);

/// Asks the terminal to report the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnableMouseCapture;

impl crate::Command for EnableMouseCapture {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        // The Windows console reports it through input records, which the console mode turns on.
        #[cfg(windows)]
        crate::sys::capture_mouse();
        f.write_str("\x1b[?1000h\x1b[?1002h\x1b[?1003h\x1b[?1015h\x1b[?1006h")
    }
}

/// Turns bytes from a Unix terminal into events. Returns the events and how many bytes it used; an incomplete
/// escape sequence at the end is left for the next read unless `final_read` says nothing more is coming.
#[cfg_attr(windows, allow(dead_code))]
pub(crate) fn parse(bytes: &[u8], final_read: bool) -> (Vec<Event>, usize) {
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match parse_one(&bytes[i..], final_read) {
            Some((event, used)) => {
                if let Some(e) = event {
                    out.push(e);
                }
                i += used;
            }
            None => break,
        }
    }
    (out, i)
}

fn key(code: KeyCode, modifiers: KeyModifiers) -> Option<Event> {
    Some(Event::Key(KeyEvent::new(code, modifiers)))
}

/// xterm modifier parameter: 1 + shift(1) + alt(2) + ctrl(4) + meta(8).
fn modifiers_of(param: u16) -> KeyModifiers {
    let m = param.saturating_sub(1);
    let mut out = KeyModifiers::NONE;
    if m & 1 != 0 {
        out |= KeyModifiers::SHIFT;
    }
    if m & 2 != 0 {
        out |= KeyModifiers::ALT;
    }
    if m & 4 != 0 {
        out |= KeyModifiers::CONTROL;
    }
    if m & 8 != 0 {
        out |= KeyModifiers::META;
    }
    out
}

fn parse_one(b: &[u8], final_read: bool) -> Option<(Option<Event>, usize)> {
    let none = KeyModifiers::NONE;
    match b[0] {
        0x1b => {
            if b.len() == 1 {
                return if final_read { Some((key(KeyCode::Esc, none), 1)) } else { None };
            }
            match b[1] {
                b'[' => parse_csi(b, final_read),
                b'O' => {
                    if b.len() < 3 {
                        return if final_read { Some((key(KeyCode::Char('O'), KeyModifiers::ALT), 2)) } else { None };
                    }
                    let code = match b[2] {
                        b'A' => KeyCode::Up,
                        b'B' => KeyCode::Down,
                        b'C' => KeyCode::Right,
                        b'D' => KeyCode::Left,
                        b'H' => KeyCode::Home,
                        b'F' => KeyCode::End,
                        b'P' => KeyCode::F(1),
                        b'Q' => KeyCode::F(2),
                        b'R' => KeyCode::F(3),
                        b'S' => KeyCode::F(4),
                        b'M' => KeyCode::Enter,
                        _ => return Some((None, 3)),
                    };
                    Some((key(code, none), 3))
                }
                0x1b => Some((key(KeyCode::Esc, none), 1)),
                _ => {
                    // ESC followed by a key is that key with Alt.
                    let (event, used) = parse_one(&b[1..], final_read)?;
                    let event = event.map(|e| match e {
                        Event::Key(mut k) => {
                            k.modifiers |= KeyModifiers::ALT;
                            Event::Key(k)
                        }
                        other => other,
                    });
                    Some((event, used + 1))
                }
            }
        }
        b'\r' | b'\n' => Some((key(KeyCode::Enter, none), 1)),
        b'\t' => Some((key(KeyCode::Tab, none), 1)),
        0x7f | 0x08 => Some((key(KeyCode::Backspace, none), 1)),
        0x00 => Some((key(KeyCode::Char(' '), KeyModifiers::CONTROL), 1)),
        c @ 0x01..=0x1a => Some((key(KeyCode::Char((c - 1 + b'a') as char), KeyModifiers::CONTROL), 1)),
        c @ 0x1c..=0x1f => Some((key(KeyCode::Char((c - 0x1c + b'4') as char), KeyModifiers::CONTROL), 1)),
        c => {
            let len = match c {
                0x00..=0x7f => 1,
                0xc0..=0xdf => 2,
                0xe0..=0xef => 3,
                0xf0..=0xf7 => 4,
                _ => return Some((None, 1)),
            };
            if b.len() < len {
                return if final_read { Some((None, b.len())) } else { None };
            }
            match std::str::from_utf8(&b[..len]).ok().and_then(|s| s.chars().next()) {
                Some(ch) => {
                    let m = if ch.is_uppercase() { KeyModifiers::SHIFT } else { none };
                    Some((key(KeyCode::Char(ch), m), len))
                }
                None => Some((None, 1)),
            }
        }
    }
}

fn parse_csi(b: &[u8], final_read: bool) -> Option<(Option<Event>, usize)> {
    // ESC [ params final, where the final byte is 0x40..=0x7e.
    let end = b[2..].iter().position(|c| (0x40..=0x7e).contains(c));
    let Some(end) = end.map(|e| e + 2) else {
        return if final_read { Some((None, b.len())) } else { None };
    };
    let used = end + 1;
    let body = &b[2..end];
    let fin = b[end];
    if body.first() == Some(&b'<') {
        return Some((parse_sgr_mouse(&body[1..], fin), used));
    }
    let text = std::str::from_utf8(body).unwrap_or("");
    let params: Vec<u16> = text.split(';').map(|p| p.parse().unwrap_or(0)).collect();
    let first = params.first().copied().unwrap_or(0);
    let mods = modifiers_of(params.get(1).copied().unwrap_or(1));
    let code = match fin {
        b'A' => KeyCode::Up,
        b'B' => KeyCode::Down,
        b'C' => KeyCode::Right,
        b'D' => KeyCode::Left,
        b'H' => KeyCode::Home,
        b'F' => KeyCode::End,
        b'Z' => return Some((key(KeyCode::BackTab, KeyModifiers::SHIFT), used)),
        b'P' => KeyCode::F(1),
        b'Q' => KeyCode::F(2),
        b'S' => KeyCode::F(4),
        b'I' => return Some((Some(Event::FocusGained), used)),
        b'O' => return Some((Some(Event::FocusLost), used)),
        b'u' => {
            // The kitty keyboard protocol: CSI codepoint ; modifiers u.
            let code = match first {
                13 => KeyCode::Enter,
                27 => KeyCode::Esc,
                9 => KeyCode::Tab,
                127 => KeyCode::Backspace,
                n => match char::from_u32(n as u32) {
                    Some(c) => KeyCode::Char(c),
                    None => return Some((None, used)),
                },
            };
            return Some((key(code, mods), used));
        }
        b'~' => match first {
            1 | 7 => KeyCode::Home,
            2 => KeyCode::Insert,
            3 => KeyCode::Delete,
            4 | 8 => KeyCode::End,
            5 => KeyCode::PageUp,
            6 => KeyCode::PageDown,
            11..=15 => KeyCode::F((first - 10) as u8),
            17..=21 => KeyCode::F((first - 11) as u8),
            23 | 24 => KeyCode::F((first - 12) as u8),
            200 => return Some((paste(b, used), paste_len(b, used))),
            _ => return Some((None, used)),
        },
        _ => return Some((None, used)),
    };
    Some((key(code, mods), used))
}

/// Bracketed paste: everything up to ESC [ 201 ~.
fn paste_end(b: &[u8], start: usize) -> Option<usize> {
    b[start..].windows(6).position(|w| w == b"\x1b[201~").map(|p| start + p)
}

fn paste(b: &[u8], start: usize) -> Option<Event> {
    let end = paste_end(b, start).unwrap_or(b.len());
    Some(Event::Paste(String::from_utf8_lossy(&b[start..end]).into_owned()))
}

fn paste_len(b: &[u8], start: usize) -> usize {
    paste_end(b, start).map_or(b.len(), |e| e + 6)
}

fn parse_sgr_mouse(body: &[u8], fin: u8) -> Option<Event> {
    let text = std::str::from_utf8(body).ok()?;
    let mut it = text.split(';').map(|p| p.parse::<u16>().ok());
    let (cb, x, y) = (it.next()??, it.next()??, it.next()??);
    let mut modifiers = KeyModifiers::NONE;
    if cb & 4 != 0 {
        modifiers |= KeyModifiers::SHIFT;
    }
    if cb & 8 != 0 {
        modifiers |= KeyModifiers::ALT;
    }
    if cb & 16 != 0 {
        modifiers |= KeyModifiers::CONTROL;
    }
    let button = match cb & 3 {
        0 => MouseButton::Left,
        1 => MouseButton::Middle,
        _ => MouseButton::Right,
    };
    let kind = if cb & 64 != 0 {
        match cb & 3 {
            0 => MouseEventKind::ScrollUp,
            1 => MouseEventKind::ScrollDown,
            2 => MouseEventKind::ScrollLeft,
            _ => MouseEventKind::ScrollRight,
        }
    } else if cb & 32 != 0 {
        if cb & 3 == 3 { MouseEventKind::Moved } else { MouseEventKind::Drag(button) }
    } else if fin == b'm' {
        MouseEventKind::Up(button)
    } else {
        MouseEventKind::Down(button)
    };
    Some(Event::Mouse(MouseEvent { kind, column: x.saturating_sub(1), row: y.saturating_sub(1), modifiers }))
}
