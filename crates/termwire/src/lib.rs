//! Cascade's own terminal control, mirroring the part of `crossterm` 0.29 the workspace uses: raw mode and the
//! alternate screen, cursor movement, colours and attributes, `execute!`/`queue!`, and key and resize events.
//! Unix uses termios and poll; Windows uses the console API with virtual terminal sequences. All FFI is our own.

pub mod cursor;
pub mod event;
pub mod style;
mod sys;
pub mod terminal;

use std::fmt;
use std::io;

/// Something that can be written to a terminal as an ANSI escape sequence.
pub trait Command {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result;

    /// Commands that need a console call instead of a sequence on old Windows consoles. Our Windows layer turns on
    /// virtual terminal processing, so every command goes through `write_ansi`.
    #[cfg(windows)]
    fn execute_winapi(&self) -> io::Result<()> {
        Ok(())
    }

    #[cfg(windows)]
    fn is_ansi_code_supported(&self) -> bool {
        true
    }
}

impl<T: Command + ?Sized> Command for &T {
    fn write_ansi(&self, f: &mut impl fmt::Write) -> fmt::Result {
        (**self).write_ansi(f)
    }
}

/// Writes commands to a writer without flushing.
pub trait QueueableCommand {
    fn queue(&mut self, command: impl Command) -> io::Result<&mut Self>;
}

/// Writes commands to a writer and flushes.
pub trait ExecutableCommand {
    fn execute(&mut self, command: impl Command) -> io::Result<&mut Self>;
}

impl<W: io::Write + ?Sized> QueueableCommand for W {
    fn queue(&mut self, command: impl Command) -> io::Result<&mut Self> {
        write_command(self, &command)?;
        Ok(self)
    }
}

impl<W: io::Write + ?Sized> ExecutableCommand for W {
    fn execute(&mut self, command: impl Command) -> io::Result<&mut Self> {
        write_command(self, &command)?;
        self.flush()?;
        Ok(self)
    }
}

#[doc(hidden)]
pub fn write_command<W: io::Write + ?Sized>(w: &mut W, command: &impl Command) -> io::Result<()> {
    sys::prepare_output();
    let mut out = Ansi { writer: w, failed: None };
    let written = command.write_ansi(&mut out);
    match out.failed {
        Some(e) => Err(e),
        None => written.map_err(|_| io::Error::other("a terminal command could not be formatted")),
    }
}

/// Formats straight into the writer, keeping the I/O error `fmt::Write` cannot carry.
struct Ansi<'a, W: ?Sized> {
    writer: &'a mut W,
    failed: Option<io::Error>,
}

impl<W: io::Write + ?Sized> fmt::Write for Ansi<'_, W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.writer.write_all(s.as_bytes()).map_err(|e| {
            self.failed = Some(e);
            fmt::Error
        })
    }
}

// Writes each command to the writer, then flushes. Returns `io::Result<()>`. Method calls on `$writer` let it be
// a value (`stdout`) or a `&mut` binding alike.
#[macro_export]
macro_rules! execute {
    ($writer:expr $(, $command:expr)* $(,)?) => {{
        use ::std::io::Write as _;
        use $crate::QueueableCommand as _;
        (|| -> ::std::io::Result<()> {
            $( $writer.queue($command)?; )*
            $writer.flush()
        })()
    }};
}

// Writes each command to the writer without flushing. Returns `io::Result<()>`.
#[macro_export]
macro_rules! queue {
    ($writer:expr $(, $command:expr)* $(,)?) => {{
        use $crate::QueueableCommand as _;
        (|| -> ::std::io::Result<()> {
            $( $writer.queue($command)?; )*
            ::std::result::Result::Ok(())
        })()
    }};
}

/// Kept for code that names the old error alias.
pub type Result<T> = io::Result<T>;
