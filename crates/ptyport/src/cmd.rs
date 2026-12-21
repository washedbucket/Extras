//! CommandBuilder: the program, its arguments, environment and working directory.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct CommandBuilder {
    pub(crate) args: Vec<OsString>,
    /// The full environment the child gets: starts as ours, then edited.
    pub(crate) envs: BTreeMap<OsString, OsString>,
    pub(crate) cwd: Option<OsString>,
    pub(crate) default_prog: bool,
}

impl CommandBuilder {
    pub fn new<S: AsRef<OsStr>>(program: S) -> CommandBuilder {
        CommandBuilder {
            args: vec![program.as_ref().to_owned()],
            envs: std::env::vars_os().collect(),
            cwd: None,
            default_prog: false,
        }
    }

    pub fn from_argv(args: Vec<OsString>) -> CommandBuilder {
        CommandBuilder { args, envs: std::env::vars_os().collect(), cwd: None, default_prog: false }
    }

    /// The user's shell, started as a login shell would be.
    pub fn new_default_prog() -> CommandBuilder {
        CommandBuilder { args: Vec::new(), envs: std::env::vars_os().collect(), cwd: None, default_prog: true }
    }

    pub fn is_default_prog(&self) -> bool {
        self.default_prog
    }

    pub fn arg<S: AsRef<OsStr>>(&mut self, arg: S) {
        assert!(!self.default_prog, "attempted to add args to a default_prog builder");
        self.args.push(arg.as_ref().to_owned());
    }

    pub fn args<I, S>(&mut self, args: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        for a in args {
            self.arg(a);
        }
    }

    pub fn get_argv(&self) -> &Vec<OsString> {
        &self.args
    }

    pub fn get_argv_mut(&mut self) -> &mut Vec<OsString> {
        &mut self.args
    }

    pub fn env<K: AsRef<OsStr>, V: AsRef<OsStr>>(&mut self, key: K, value: V) {
        self.envs.insert(key.as_ref().to_owned(), value.as_ref().to_owned());
    }

    pub fn env_remove<K: AsRef<OsStr>>(&mut self, key: K) {
        self.envs.remove(key.as_ref());
    }

    pub fn env_clear(&mut self) {
        self.envs.clear();
    }

    pub fn get_env<K: AsRef<OsStr>>(&self, key: K) -> Option<&OsStr> {
        self.envs.get(key.as_ref()).map(OsString::as_os_str)
    }

    pub fn iter_full_env_as_str(&self) -> impl Iterator<Item = (&str, &str)> {
        self.envs.iter().filter_map(|(k, v)| Some((k.to_str()?, v.to_str()?)))
    }

    pub fn cwd<D: AsRef<OsStr>>(&mut self, dir: D) {
        self.cwd = Some(dir.as_ref().to_owned());
    }

    pub fn clear_cwd(&mut self) {
        self.cwd = None;
    }

    pub fn get_cwd(&self) -> Option<&OsString> {
        self.cwd.as_ref()
    }

    /// The program and arguments to run, filling in the shell for a default-program builder.
    pub(crate) fn argv(&self) -> Vec<OsString> {
        if !self.default_prog {
            return self.args.clone();
        }
        #[cfg(unix)]
        {
            let shell = self.envs.get(OsStr::new("SHELL")).cloned().unwrap_or_else(|| "/bin/sh".into());
            vec![shell]
        }
        #[cfg(windows)]
        {
            let shell = self
                .envs
                .get(OsStr::new("ComSpec"))
                .or_else(|| self.envs.get(OsStr::new("COMSPEC")))
                .cloned()
                .unwrap_or_else(|| "cmd.exe".into());
            vec![shell]
        }
    }

    pub(crate) fn working_dir(&self) -> Option<&Path> {
        self.cwd.as_deref().map(Path::new).filter(|p| p.is_dir())
    }
}
