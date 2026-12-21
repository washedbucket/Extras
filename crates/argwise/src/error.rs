//! Errors and clap's exits: help and version print to stdout and exit 0; usage errors print to stderr and exit 2.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    InvalidValue,
    UnknownArgument,
    InvalidSubcommand,
    NoEquals,
    ValueValidation,
    TooManyValues,
    TooFewValues,
    WrongNumberOfValues,
    ArgumentConflict,
    MissingRequiredArgument,
    MissingSubcommand,
    InvalidUtf8,
    DisplayHelp,
    DisplayHelpOnMissingArgumentOrSubcommand,
    DisplayVersion,
    Io,
    Format,
}

#[derive(Debug, Clone)]
pub struct Error {
    kind: ErrorKind,
    message: String,
    usage: Option<String>,
}

impl Error {
    pub fn raw(kind: ErrorKind, message: impl fmt::Display) -> Error {
        Error { kind, message: message.to_string(), usage: None }
    }

    pub(crate) fn with_usage(mut self, usage: String) -> Error {
        if self.usage.is_none()
            && !matches!(
                self.kind,
                ErrorKind::DisplayHelp
                    | ErrorKind::DisplayVersion
                    | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
            )
        {
            self.usage = Some(usage);
        }
        self
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    pub(crate) fn invalid_value(id: &str, what: &str) -> Error {
        Error::raw(ErrorKind::InvalidValue, format!("{what} for '--{}'", id.replace('_', "-")))
    }

    pub(crate) fn missing_required(id: &str) -> Error {
        Error::raw(
            ErrorKind::MissingRequiredArgument,
            format!("the following required arguments were not provided:\n  <{}>", id.to_uppercase()),
        )
    }

    pub fn exit_code(&self) -> i32 {
        if self.use_stderr() { 2 } else { 0 }
    }

    pub fn use_stderr(&self) -> bool {
        !matches!(self.kind, ErrorKind::DisplayHelp | ErrorKind::DisplayVersion)
    }

    pub fn print(&self) -> std::io::Result<()> {
        use std::io::Write;
        if self.use_stderr() {
            let mut e = std::io::stderr();
            write!(e, "{self}")?;
            e.flush()
        } else {
            let mut o = std::io::stdout();
            write!(o, "{self}")?;
            o.flush()
        }
    }

    pub fn exit(&self) -> ! {
        let _ = self.print();
        std::process::exit(self.exit_code())
    }

    pub fn render(&self) -> String {
        self.to_string()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.use_stderr() || self.kind == ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand {
            return f.write_str(&self.message);
        }
        writeln!(f, "error: {}", self.message)?;
        if let Some(u) = &self.usage {
            writeln!(f, "\n{u}\n\nFor more information, try '--help'.")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}
