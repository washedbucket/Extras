//! The platform layer: raw mode, window size and input reading.
//! termios for raw mode, TIOCGWINSZ for the size, poll on the terminal plus a SIGWINCH self-pipe for input.
//! The console API: input modes for raw mode, virtual terminal processing for output, ReadConsoleInputW for keys
//! and resizes.

#[cfg(unix)]
pub(crate) use unix::*;
#[cfg(windows)]
pub(crate) use windows::*;

#[cfg(unix)]
mod unix {
    use crate::event::{Event, parse};
    use std::io;
    use std::os::raw::{c_int, c_ulong, c_void};
    use std::sync::atomic::{AtomicI32, Ordering};
    use std::sync::{Mutex, Once};
    use std::time::Duration;

    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: i16,
        revents: i16,
    }

    unsafe extern "C" {
        fn tcgetattr(fd: c_int, termios: *mut u64) -> c_int;
        fn tcsetattr(fd: c_int, action: c_int, termios: *const u64) -> c_int;
        fn cfmakeraw(termios: *mut u64);
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        fn poll(fds: *mut PollFd, n: c_ulong, timeout: c_int) -> c_int;
        fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
        fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
        fn open(path: *const u8, flags: c_int, ...) -> c_int;
        fn isatty(fd: c_int) -> c_int;
        fn pipe(fds: *mut c_int) -> c_int;
        fn signal(signum: c_int, handler: extern "C" fn(c_int)) -> usize;
    }

    #[cfg(any(target_os = "linux", target_os = "android"))]
    const TIOCGWINSZ: c_ulong = 0x5413;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const TIOCGWINSZ: c_ulong = 0x4008_7468;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const SIGWINCH: c_int = 28;
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    const SIGWINCH: c_int = 28;
    const TCSANOW: c_int = 0;
    const POLLIN: i16 = 1;
    const O_RDWR: c_int = 2;

    /// The saved terminal settings, opaque: termios differs between Linux (60 bytes) and macOS (72 bytes).
    static ORIGINAL: Mutex<Option<[u64; 16]>> = Mutex::new(None);
    static WINCH_WRITE: AtomicI32 = AtomicI32::new(-1);
    static WINCH_READ: AtomicI32 = AtomicI32::new(-1);
    static PENDING: Mutex<Vec<u8>> = Mutex::new(Vec::new());

    /// The terminal: stdin when it is one, otherwise /dev/tty.
    fn tty() -> c_int {
        static FD: AtomicI32 = AtomicI32::new(-1);
        let fd = FD.load(Ordering::Relaxed);
        if fd >= 0 {
            return fd;
        }
        let fd = if unsafe { isatty(0) } == 1 { 0 } else { unsafe { open(b"/dev/tty\0".as_ptr(), O_RDWR) } };
        let fd = if fd < 0 { 0 } else { fd };
        FD.store(fd, Ordering::Relaxed);
        fd
    }

    pub(crate) fn prepare_output() {}

    pub(crate) fn enable_raw_mode() -> io::Result<()> {
        let mut original = ORIGINAL.lock().unwrap_or_else(|e| e.into_inner());
        if original.is_some() {
            return Ok(());
        }
        let mut t = [0u64; 16];
        if unsafe { tcgetattr(tty(), t.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let saved = t;
        unsafe { cfmakeraw(t.as_mut_ptr()) };
        if unsafe { tcsetattr(tty(), TCSANOW, t.as_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        *original = Some(saved);
        Ok(())
    }

    pub(crate) fn disable_raw_mode() -> io::Result<()> {
        let mut original = ORIGINAL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = original.take() {
            if unsafe { tcsetattr(tty(), TCSANOW, t.as_ptr()) } != 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub(crate) fn is_raw_mode_enabled() -> bool {
        ORIGINAL.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    pub(crate) fn size() -> io::Result<(u16, u16)> {
        let mut ws = [0u16; 4];
        if unsafe { ioctl(tty(), TIOCGWINSZ, ws.as_mut_ptr()) } == 0 && ws[1] > 0 {
            return Ok((ws[1], ws[0]));
        }
        // Fall back to the variables shells export.
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse().ok());
        match (env("COLUMNS"), env("LINES")) {
            (Some(c), Some(r)) => Ok((c, r)),
            _ => Err(io::Error::last_os_error()),
        }
    }

    extern "C" fn on_winch(_: c_int) {
        let fd = WINCH_WRITE.load(Ordering::Relaxed);
        let b = 1u8;
        unsafe { write(fd, (&b as *const u8).cast(), 1) };
    }

    fn winch_fd() -> c_int {
        static START: Once = Once::new();
        START.call_once(|| {
            let mut fds = [0 as c_int; 2];
            if unsafe { pipe(fds.as_mut_ptr()) } == 0 {
                WINCH_READ.store(fds[0], Ordering::Relaxed);
                WINCH_WRITE.store(fds[1], Ordering::Relaxed);
                unsafe { signal(SIGWINCH, on_winch) };
            }
        });
        WINCH_READ.load(Ordering::Relaxed)
    }

    fn millis(t: Option<Duration>) -> c_int {
        t.map_or(-1, |d| d.as_millis().min(c_int::MAX as u128) as c_int)
    }

    pub(crate) fn read_events(timeout: Option<Duration>) -> io::Result<Vec<Event>> {
        let winch = winch_fd();
        let mut fds =
            [PollFd { fd: tty(), events: POLLIN, revents: 0 }, PollFd { fd: winch, events: POLLIN, revents: 0 }];
        let n = unsafe { poll(fds.as_mut_ptr(), if winch >= 0 { 2 } else { 1 }, millis(timeout)) };
        if n < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::Interrupted { Ok(Vec::new()) } else { Err(e) };
        }
        let mut out = Vec::new();
        if winch >= 0 && fds[1].revents != 0 {
            let mut drain = [0u8; 64];
            unsafe { read(winch, drain.as_mut_ptr().cast(), drain.len()) };
            if let Ok((c, r)) = size() {
                out.push(Event::Resize(c, r));
            }
        }
        if fds[0].revents != 0 {
            let mut buf = [0u8; 1024];
            let got = unsafe { read(tty(), buf.as_mut_ptr().cast(), buf.len()) };
            if got > 0 {
                let mut pending = PENDING.lock().unwrap_or_else(|e| e.into_inner());
                pending.extend_from_slice(&buf[..got as usize]);
                // A lone ESC may be the start of a sequence still on its way; give it a moment before calling it Esc.
                let mut more = [PollFd { fd: tty(), events: POLLIN, revents: 0 }];
                let incomplete = pending.last() == Some(&0x1b) || pending.contains(&0x1b);
                let final_read = !incomplete || unsafe { poll(more.as_mut_ptr(), 1, 15) } <= 0;
                let (events, used) = parse(&pending, final_read);
                pending.drain(..used);
                out.extend(events);
            }
        }
        Ok(out)
    }

    pub(crate) fn cursor_position() -> io::Result<(u16, u16)> {
        // Ask with DSR 6 and read the "ESC [ row ; col R" answer directly from the terminal.
        let fd = tty();
        let ask = b"\x1b[6n";
        unsafe { write(1, ask.as_ptr().cast(), ask.len()) };
        let mut answer = Vec::new();
        let mut fds = [PollFd { fd, events: POLLIN, revents: 0 }];
        while unsafe { poll(fds.as_mut_ptr(), 1, 2000) } > 0 {
            let mut b = [0u8; 32];
            let n = unsafe { read(fd, b.as_mut_ptr().cast(), b.len()) };
            if n <= 0 {
                break;
            }
            answer.extend_from_slice(&b[..n as usize]);
            if answer.contains(&b'R') {
                break;
            }
        }
        let text = String::from_utf8_lossy(&answer);
        let inner =
            text.rsplit("\x1b[").next().and_then(|s| s.strip_suffix('R').or_else(|| s.split('R').next())).unwrap_or("");
        let mut parts = inner.split(';').map(|p| p.parse::<u16>().ok());
        match (parts.next().flatten(), parts.next().flatten()) {
            (Some(row), Some(col)) => Ok((col.saturating_sub(1), row.saturating_sub(1))),
            _ => Err(io::Error::other("the terminal did not report the cursor position")),
        }
    }
}

#[cfg(windows)]
mod windows {
    use crate::event::{
        Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
    };
    use std::ffi::c_void;
    use std::io;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Mutex, Once};
    use std::time::Duration;

    type Handle = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct InputRecord {
        event_type: u16,
        _pad: u16,
        data: [u8; 16],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> Handle;
        fn GetConsoleMode(handle: Handle, mode: *mut u32) -> i32;
        fn SetConsoleMode(handle: Handle, mode: u32) -> i32;
        fn GetConsoleScreenBufferInfo(handle: Handle, info: *mut [u16; 11]) -> i32;
        fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
        fn ReadConsoleInputW(handle: Handle, records: *mut InputRecord, len: u32, read: *mut u32) -> i32;
    }

    const STD_INPUT: u32 = -10i32 as u32;
    const STD_OUTPUT: u32 = -11i32 as u32;
    const ENABLE_PROCESSED_INPUT: u32 = 0x1;
    const ENABLE_LINE_INPUT: u32 = 0x2;
    const ENABLE_ECHO_INPUT: u32 = 0x4;
    const ENABLE_WINDOW_INPUT: u32 = 0x8;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x4;
    const WAIT_OBJECT_0: u32 = 0;
    const ENABLE_MOUSE_INPUT: u32 = 0x10;
    const ENABLE_QUICK_EDIT_MODE: u32 = 0x40;
    const ENABLE_EXTENDED_FLAGS: u32 = 0x80;

    static ORIGINAL: Mutex<Option<u32>> = Mutex::new(None);

    fn handle(which: u32) -> Handle {
        unsafe { GetStdHandle(which) }
    }

    /// Lets the console understand our escape sequences; done once before the first command.
    pub(crate) fn prepare_output() {
        static START: Once = Once::new();
        START.call_once(|| {
            let out = handle(STD_OUTPUT);
            let mut mode = 0u32;
            if unsafe { GetConsoleMode(out, &mut mode) } != 0 {
                unsafe { SetConsoleMode(out, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) };
            }
        });
    }

    /// Has the console report the mouse as input records. Quick edit would take the clicks for text selection;
    /// leaving raw mode puts it back.
    pub(crate) fn capture_mouse() {
        let input = handle(STD_INPUT);
        let mut mode = 0u32;
        if unsafe { GetConsoleMode(input, &mut mode) } != 0 {
            unsafe {
                SetConsoleMode(input, (mode | ENABLE_MOUSE_INPUT | ENABLE_EXTENDED_FLAGS) & !ENABLE_QUICK_EDIT_MODE)
            };
        }
    }

    /// A MOUSE_EVENT_RECORD: position (two i16), buttons, control keys and event flags (u32 each). `held` is the
    /// buttons of the record before, as a press is a button that was not down then.
    fn mouse(d: &[u8; 16], held: u32) -> (Option<Event>, u32) {
        let word = |at: usize| u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
        let (x, y) = (u16::from_le_bytes([d[0], d[1]]), u16::from_le_bytes([d[2], d[3]]));
        let (buttons, state, flags) = (word(4), word(8), word(12));
        let pressed = buttons & !held;
        let kind = match flags {
            4 => Some(if (buttons >> 16) as i16 > 0 { MouseEventKind::ScrollUp } else { MouseEventKind::ScrollDown }),
            // A press, or the second press of a double click.
            0 | 2 if pressed & 1 != 0 => Some(MouseEventKind::Down(MouseButton::Left)),
            0 | 2 if pressed & 2 != 0 => Some(MouseEventKind::Down(MouseButton::Right)),
            _ => None,
        };
        let mut modifiers = KeyModifiers::NONE;
        if state & 0x10 != 0 {
            modifiers |= KeyModifiers::SHIFT;
        }
        if state & 0x0c != 0 {
            modifiers |= KeyModifiers::CONTROL;
        }
        if state & 0x03 != 0 {
            modifiers |= KeyModifiers::ALT;
        }
        // Positions count from the top of the screen buffer; the program counts from the top of the window.
        let mut info = [0u16; 11];
        let (left, top) = if unsafe { GetConsoleScreenBufferInfo(handle(STD_OUTPUT), &mut info) } != 0 {
            (info[5], info[6])
        } else {
            (0, 0)
        };
        let event = kind.map(|kind| {
            Event::Mouse(MouseEvent { kind, column: x.saturating_sub(left), row: y.saturating_sub(top), modifiers })
        });
        (event, buttons & 0xffff)
    }

    pub(crate) fn enable_raw_mode() -> io::Result<()> {
        prepare_output();
        let input = handle(STD_INPUT);
        let mut mode = 0u32;
        if unsafe { GetConsoleMode(input, &mut mode) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut original = ORIGINAL.lock().unwrap_or_else(|e| e.into_inner());
        if original.is_none() {
            *original = Some(mode);
        }
        let raw = (mode & !(ENABLE_LINE_INPUT | ENABLE_ECHO_INPUT | ENABLE_PROCESSED_INPUT)) | ENABLE_WINDOW_INPUT;
        if unsafe { SetConsoleMode(input, raw) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn disable_raw_mode() -> io::Result<()> {
        if let Some(mode) = ORIGINAL.lock().unwrap_or_else(|e| e.into_inner()).take()
            && unsafe { SetConsoleMode(handle(STD_INPUT), mode | ENABLE_EXTENDED_FLAGS) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn is_raw_mode_enabled() -> bool {
        ORIGINAL.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    pub(crate) fn size() -> io::Result<(u16, u16)> {
        // CONSOLE_SCREEN_BUFFER_INFO as 11 u16: size(2), cursor(2), attributes, window rect (left, top, right,
        // bottom), maximum size(2).
        let mut info = [0u16; 11];
        if unsafe { GetConsoleScreenBufferInfo(handle(STD_OUTPUT), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let (left, top, right, bottom) = (info[5] as i16, info[6] as i16, info[7] as i16, info[8] as i16);
        Ok(((right - left + 1).max(0) as u16, (bottom - top + 1).max(0) as u16))
    }

    pub(crate) fn cursor_position() -> io::Result<(u16, u16)> {
        let mut info = [0u16; 11];
        if unsafe { GetConsoleScreenBufferInfo(handle(STD_OUTPUT), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((info[2], info[3].saturating_sub(info[6])))
    }

    fn key_code(vk: u16, ch: u16) -> Option<KeyCode> {
        Some(match vk {
            0x08 => KeyCode::Backspace,
            0x09 => KeyCode::Tab,
            0x0d => KeyCode::Enter,
            0x1b => KeyCode::Esc,
            0x21 => KeyCode::PageUp,
            0x22 => KeyCode::PageDown,
            0x23 => KeyCode::End,
            0x24 => KeyCode::Home,
            0x25 => KeyCode::Left,
            0x26 => KeyCode::Up,
            0x27 => KeyCode::Right,
            0x28 => KeyCode::Down,
            0x2d => KeyCode::Insert,
            0x2e => KeyCode::Delete,
            0x70..=0x87 => KeyCode::F((vk - 0x6f) as u8),
            // Modifier keys alone are not events.
            0x10 | 0x11 | 0x12 | 0x14 | 0x5b | 0x5c => return None,
            _ => {
                let c = char::from_u32(ch as u32).filter(|c| *c != '\0')?;
                // With Ctrl held the console gives control characters; map them back to letters.
                if (1..=26).contains(&(c as u32)) {
                    KeyCode::Char((b'a' + c as u8 - 1) as char)
                } else {
                    KeyCode::Char(c)
                }
            }
        })
    }

    pub(crate) fn read_events(timeout: Option<Duration>) -> io::Result<Vec<Event>> {
        let input = handle(STD_INPUT);
        let ms = timeout.map_or(u32::MAX, |d| d.as_millis().min(u32::MAX as u128 - 1) as u32);
        if unsafe { WaitForSingleObject(input, ms) } != WAIT_OBJECT_0 {
            return Ok(Vec::new());
        }
        let mut records = [InputRecord { event_type: 0, _pad: 0, data: [0; 16] }; 64];
        let mut n = 0u32;
        if unsafe { ReadConsoleInputW(input, records.as_mut_ptr(), records.len() as u32, &mut n) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut out = Vec::new();
        for r in &records[..n as usize] {
            let d = &r.data;
            match r.event_type {
                1 => {
                    // KEY_EVENT_RECORD: down (i32), repeat, virtual key, scan code, char (u16 each), control state.
                    let down = i32::from_le_bytes([d[0], d[1], d[2], d[3]]) != 0;
                    let vk = u16::from_le_bytes([d[6], d[7]]);
                    let ch = u16::from_le_bytes([d[10], d[11]]);
                    let state = u32::from_le_bytes([d[12], d[13], d[14], d[15]]);
                    let mut modifiers = KeyModifiers::NONE;
                    if state & 0x10 != 0 {
                        modifiers |= KeyModifiers::SHIFT;
                    }
                    if state & 0x0c != 0 {
                        modifiers |= KeyModifiers::CONTROL;
                    }
                    if state & 0x03 != 0 {
                        modifiers |= KeyModifiers::ALT;
                    }
                    let Some(mut code) = key_code(vk, ch) else { continue };
                    if code == KeyCode::Tab && modifiers.contains(KeyModifiers::SHIFT) {
                        code = KeyCode::BackTab;
                    }
                    let kind = if down { KeyEventKind::Press } else { KeyEventKind::Release };
                    out.push(Event::Key(KeyEvent { code, modifiers, kind, state: KeyEventState::empty() }));
                }
                2 => {
                    static HELD: AtomicU32 = AtomicU32::new(0);
                    let (event, held) = mouse(d, HELD.load(Ordering::Relaxed));
                    HELD.store(held, Ordering::Relaxed);
                    out.extend(event);
                }
                4 => {
                    if let Ok((c, rows)) = size() {
                        out.push(Event::Resize(c, rows));
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }
}
