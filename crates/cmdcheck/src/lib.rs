//! Cascade's own `assert_cmd`: find a binary the workspace builds (`cargo_bin`), run it and check its exit code and
//! output with `.assert().success().stdout(...)`.
//! Finding the binaries Cargo built.
//! The few `predicates` checks tests reach for, so they need no second crate.
//! Current limit: only contains/starts_with/ends_with/is_empty/function, add more if a test needs them.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{self, Output};

pub mod cargo {
    use super::*;

    /// Why a binary could not be found.
    #[derive(Debug)]
    pub struct CargoError(pub(crate) String);

    impl fmt::Display for CargoError {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.0)
        }
    }

    impl std::error::Error for CargoError {}

    /// The path of a binary target: Cargo's `CARGO_BIN_EXE_<name>` for integration tests, else the target folder the
    /// running test lives in.
    pub fn cargo_bin<S: AsRef<str>>(name: S) -> PathBuf {
        let name = name.as_ref();
        if let Some(p) = std::env::var_os(format!("CARGO_BIN_EXE_{name}")) {
            return p.into();
        }
        let mut dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
        // Test binaries live in target/<profile>/deps; the binaries one folder up.
        if dir.ends_with("deps") {
            dir.pop();
        }
        dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    }

    /// `std::process::Command::cargo_bin("name")`.
    pub trait CommandCargoExt: Sized {
        fn cargo_bin<S: AsRef<str>>(name: S) -> Result<Self, CargoError>;
    }

    impl CommandCargoExt for process::Command {
        fn cargo_bin<S: AsRef<str>>(name: S) -> Result<Self, CargoError> {
            let path = cargo_bin(name.as_ref());
            if !path.is_file() {
                return Err(CargoError(format!("binary `{}` not found at {}", name.as_ref(), path.display())));
            }
            Ok(process::Command::new(path))
        }
    }

    impl CommandCargoExt for crate::Command {
        fn cargo_bin<S: AsRef<str>>(name: S) -> Result<Self, CargoError> {
            process::Command::cargo_bin(name).map(crate::Command::from_std)
        }
    }
}

pub use cargo::CommandCargoExt;

/// A `std::process::Command` that remembers stdin and can be asserted on.
pub struct Command {
    cmd: process::Command,
    stdin: Option<Vec<u8>>,
}

impl Command {
    pub fn new<S: AsRef<OsStr>>(program: S) -> Self {
        Self::from_std(process::Command::new(program))
    }

    pub fn from_std(cmd: process::Command) -> Self {
        Command { cmd, stdin: None }
    }

    pub fn cargo_bin<S: AsRef<str>>(name: S) -> Result<Self, cargo::CargoError> {
        <Self as CommandCargoExt>::cargo_bin(name)
    }

    pub fn write_stdin<S: Into<Vec<u8>>>(&mut self, buffer: S) -> &mut Self {
        self.stdin = Some(buffer.into());
        self
    }

    pub fn arg<S: AsRef<OsStr>>(&mut self, arg: S) -> &mut Self {
        self.cmd.arg(arg);
        self
    }

    pub fn args<I: IntoIterator<Item = S>, S: AsRef<OsStr>>(&mut self, args: I) -> &mut Self {
        self.cmd.args(args);
        self
    }

    pub fn env<K: AsRef<OsStr>, V: AsRef<OsStr>>(&mut self, key: K, val: V) -> &mut Self {
        self.cmd.env(key, val);
        self
    }

    pub fn envs<I: IntoIterator<Item = (K, V)>, K: AsRef<OsStr>, V: AsRef<OsStr>>(&mut self, vars: I) -> &mut Self {
        self.cmd.envs(vars);
        self
    }

    pub fn env_remove<K: AsRef<OsStr>>(&mut self, key: K) -> &mut Self {
        self.cmd.env_remove(key);
        self
    }

    pub fn env_clear(&mut self) -> &mut Self {
        self.cmd.env_clear();
        self
    }

    pub fn current_dir<P: AsRef<Path>>(&mut self, dir: P) -> &mut Self {
        self.cmd.current_dir(dir);
        self
    }

    pub fn output(&mut self) -> std::io::Result<Output> {
        use std::io::Write;
        let Some(input) = self.stdin.clone() else {
            return self.cmd.stdin(process::Stdio::null()).output();
        };
        let mut child = self
            .cmd
            .stdin(process::Stdio::piped())
            .stdout(process::Stdio::piped())
            .stderr(process::Stdio::piped())
            .spawn()?;
        let mut pipe = child.stdin.take().expect("piped");
        // Write on a thread so a child that fills its stdout before reading stdin cannot deadlock us.
        let writer = std::thread::spawn(move || pipe.write_all(&input));
        let out = child.wait_with_output()?;
        let _ = writer.join();
        Ok(out)
    }

    pub fn ok(&mut self) -> Result<Output, OutputError> {
        let out = self.output().map_err(|e| OutputError { msg: e.to_string(), output: None })?;
        out.ok()
    }

    pub fn unwrap(&mut self) -> Output {
        self.ok().unwrap_or_else(|e| panic!("{e}"))
    }

    pub fn assert(&mut self) -> Assert {
        let out = self.output().unwrap_or_else(|e| panic!("failed to run {:?}: {e}", self.cmd));
        Assert::new(out)
    }

    pub fn get_program(&self) -> &OsStr {
        self.cmd.get_program()
    }
}

impl From<process::Command> for Command {
    fn from(cmd: process::Command) -> Self {
        Command::from_std(cmd)
    }
}

impl fmt::Debug for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.cmd.fmt(f)
    }
}

/// A run that ended badly.
#[derive(Debug)]
pub struct OutputError {
    msg: String,
    output: Option<Output>,
}

impl OutputError {
    pub fn as_output(&self) -> Option<&Output> {
        self.output.as_ref()
    }
}

impl fmt::Display for OutputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)?;
        if let Some(o) = &self.output {
            write!(
                f,
                "\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )?;
        }
        Ok(())
    }
}

impl std::error::Error for OutputError {}

/// `Output::ok()` and `.assert()` on a finished run.
pub trait OutputOkExt {
    fn ok(self) -> Result<Output, OutputError>;
    fn unwrap(self) -> Output;
}

impl OutputOkExt for Output {
    fn ok(self) -> Result<Output, OutputError> {
        if self.status.success() {
            Ok(self)
        } else {
            Err(OutputError { msg: format!("command failed: {}", self.status), output: Some(self) })
        }
    }

    fn unwrap(self) -> Output {
        OutputOkExt::ok(self).unwrap_or_else(|e| panic!("{e}"))
    }
}

pub trait OutputAssertExt {
    fn assert(self) -> Assert;
}

impl OutputAssertExt for Output {
    fn assert(self) -> Assert {
        Assert::new(self)
    }
}

impl OutputAssertExt for &mut process::Command {
    fn assert(self) -> Assert {
        let out = self.output().unwrap_or_else(|e| panic!("failed to run {self:?}: {e}"));
        Assert::new(out)
    }
}

pub mod prelude {
    pub use crate::cargo::CommandCargoExt;
    pub use crate::{OutputAssertExt, OutputOkExt};
}

pub mod assert {
    pub use crate::{Assert, IntoOutputPredicate, OutputAssertExt};
}

/// A check on stdout or stderr: exact text or bytes, or a predicate from `predicate`.
pub trait IntoOutputPredicate {
    fn check(&self, actual: &[u8]) -> Result<(), String>;
}

impl IntoOutputPredicate for &str {
    fn check(&self, actual: &[u8]) -> Result<(), String> {
        (actual == self.as_bytes()).then_some(()).ok_or_else(|| format!("expected {:?}", self))
    }
}

impl IntoOutputPredicate for String {
    fn check(&self, actual: &[u8]) -> Result<(), String> {
        self.as_str().check(actual)
    }
}

impl IntoOutputPredicate for &[u8] {
    fn check(&self, actual: &[u8]) -> Result<(), String> {
        (actual == *self).then_some(()).ok_or_else(|| format!("expected {:?}", String::from_utf8_lossy(self)))
    }
}

impl IntoOutputPredicate for Vec<u8> {
    fn check(&self, actual: &[u8]) -> Result<(), String> {
        self.as_slice().check(actual)
    }
}

pub mod predicate {
    use super::IntoOutputPredicate;

    pub struct Pred(Box<dyn Fn(&str) -> bool>, String);

    impl IntoOutputPredicate for Pred {
        fn check(&self, actual: &[u8]) -> Result<(), String> {
            (self.0)(&String::from_utf8_lossy(actual)).then_some(()).ok_or_else(|| self.1.clone())
        }
    }

    impl Pred {
        #[allow(clippy::should_implement_trait)]
        pub fn not(self) -> Pred {
            let Pred(f, d) = self;
            Pred(Box::new(move |s| !f(s)), format!("not {d}"))
        }
    }

    pub fn function<F: Fn(&str) -> bool + 'static>(f: F) -> Pred {
        Pred(Box::new(f), "function returned false".into())
    }

    pub mod str {
        use super::Pred;

        pub fn contains<S: Into<String>>(needle: S) -> Pred {
            let n = needle.into();
            let d = format!("expected to contain {n:?}");
            Pred(Box::new(move |s| s.contains(&n)), d)
        }

        pub fn starts_with<S: Into<String>>(p: S) -> Pred {
            let n = p.into();
            let d = format!("expected to start with {n:?}");
            Pred(Box::new(move |s| s.starts_with(&n)), d)
        }

        pub fn ends_with<S: Into<String>>(p: S) -> Pred {
            let n = p.into();
            let d = format!("expected to end with {n:?}");
            Pred(Box::new(move |s| s.ends_with(&n)), d)
        }

        pub fn is_empty() -> Pred {
            Pred(Box::new(|s| s.is_empty()), "expected empty".into())
        }

        pub fn diff<S: Into<String>>(expected: S) -> Pred {
            let n = expected.into();
            let d = format!("expected {n:?}");
            Pred(Box::new(move |s| s == n), d)
        }
    }
}

/// The result of a run, checked step by step; each failed check panics with the output.
pub struct Assert {
    output: Output,
}

impl Assert {
    pub fn new(output: Output) -> Self {
        Assert { output }
    }

    pub fn get_output(&self) -> &Output {
        &self.output
    }

    #[track_caller]
    fn fail(&self, why: &str) -> ! {
        panic!(
            "assertion failed: {why}\nstatus: {}\nstdout: {}\nstderr: {}",
            self.output.status,
            String::from_utf8_lossy(&self.output.stdout),
            String::from_utf8_lossy(&self.output.stderr)
        )
    }

    #[track_caller]
    pub fn success(self) -> Self {
        if !self.output.status.success() {
            self.fail("expected success");
        }
        self
    }

    #[track_caller]
    pub fn failure(self) -> Self {
        if self.output.status.success() || self.output.status.code().is_none() {
            self.fail("expected failure");
        }
        self
    }

    #[track_caller]
    pub fn interrupted(self) -> Self {
        if self.output.status.code().is_some() {
            self.fail("expected the process to be killed by a signal");
        }
        self
    }

    #[track_caller]
    pub fn code(self, code: i32) -> Self {
        if self.output.status.code() != Some(code) {
            self.fail(&format!("expected exit code {code}"));
        }
        self
    }

    #[track_caller]
    pub fn stdout<P: IntoOutputPredicate>(self, pred: P) -> Self {
        if let Err(why) = pred.check(&self.output.stdout) {
            self.fail(&format!("stdout: {why}"));
        }
        self
    }

    #[track_caller]
    pub fn stderr<P: IntoOutputPredicate>(self, pred: P) -> Self {
        if let Err(why) = pred.check(&self.output.stderr) {
            self.fail(&format!("stderr: {why}"));
        }
        self
    }
}

impl fmt::Debug for Assert {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.output.fmt(f)
    }
}
