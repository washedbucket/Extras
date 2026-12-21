//! Cascade's own command-line parsing, mirroring the part of `clap` 4.5 the workspace uses: `#[derive(Parser,
//! Subcommand, Args, ValueEnum)]` with `#[command(...)]`, `#[arg(...)]` and `#[value(...)]`, plus the builder
//! model the derives produce (`Command`, `Arg`, `ArgMatches`), help and version output, and clap's error exits.
//! What the derives expand to: value conversion by autoref specialisation (ValueEnum first, then FromStr) and
//! the helpers that read typed fields from matches.

pub mod builder;
mod error;
mod parse;

pub use builder::{Arg, ArgAction, Command, PossibleValue};
pub use clap_derive::{Args, Parser, Subcommand, ValueEnum};
pub use error::{Error, ErrorKind};
pub use parse::ArgMatches;

use std::ffi::OsString;

/// Builds the command a type parses.
pub trait CommandFactory: Sized {
    fn command() -> Command;
    fn command_for_update() -> Command {
        Self::command()
    }
}

/// Fills a value from parsed matches.
pub trait FromArgMatches: Sized {
    fn from_arg_matches(matches: &ArgMatches) -> Result<Self, Error>;
    fn from_arg_matches_mut(matches: &mut ArgMatches) -> Result<Self, Error> {
        Self::from_arg_matches(matches)
    }
    fn update_from_arg_matches(&mut self, matches: &ArgMatches) -> Result<(), Error> {
        *self = Self::from_arg_matches(matches)?;
        Ok(())
    }
}

/// A group of arguments that can be added to a command.
pub trait Args: FromArgMatches + Sized {
    fn augment_args(cmd: Command) -> Command;
    fn augment_args_for_update(cmd: Command) -> Command {
        Self::augment_args(cmd)
    }
}

/// An enum of subcommands.
pub trait Subcommand: FromArgMatches + Sized {
    fn augment_subcommands(cmd: Command) -> Command;
    fn augment_subcommands_for_update(cmd: Command) -> Command {
        Self::augment_subcommands(cmd)
    }
    fn has_subcommand(name: &str) -> bool;
}

/// An enum whose variants are argument values.
pub trait ValueEnum: Sized + Clone {
    fn value_variants<'a>() -> &'a [Self];
    fn to_possible_value(&self) -> Option<PossibleValue>;

    fn from_str(input: &str, ignore_case: bool) -> Result<Self, String> {
        Self::value_variants()
            .iter()
            .find(|v| v.to_possible_value().is_some_and(|p| p.matches(input, ignore_case)))
            .cloned()
            .ok_or_else(|| {
                let names: Vec<String> = Self::value_variants()
                    .iter()
                    .filter_map(|v| v.to_possible_value())
                    .filter(|p| !p.is_hide_set())
                    .map(|p| p.get_name().to_string())
                    .collect();
                format!("invalid value '{input}' [possible values: {}]", names.join(", "))
            })
    }
}

/// Parses the command line into a type.
pub trait Parser: FromArgMatches + CommandFactory + Sized {
    fn parse() -> Self {
        Self::try_parse().unwrap_or_else(|e| e.exit())
    }

    fn try_parse() -> Result<Self, Error> {
        Self::try_parse_from(std::env::args_os())
    }

    fn parse_from<I, T>(args: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        Self::try_parse_from(args).unwrap_or_else(|e| e.exit())
    }

    fn try_parse_from<I, T>(args: I) -> Result<Self, Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        let matches = Self::command().try_get_matches_from(args)?;
        Self::from_arg_matches(&matches)
    }

    fn update_from<I, T>(&mut self, args: I)
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        if let Err(e) = Self::command().try_get_matches_from(args).and_then(|m| self.update_from_arg_matches(&m)) {
            e.exit()
        }
    }
}

#[doc(hidden)]
pub mod __private {
    use crate::{ArgMatches, Error, ValueEnum};
    use std::marker::PhantomData;
    use std::str::FromStr;

    pub struct Parse<T>(PhantomData<T>);

    impl<T> Parse<T> {
        #[allow(clippy::new_without_default)]
        pub fn new() -> Self {
            Parse(PhantomData)
        }
    }

    pub trait ViaValueEnum<T> {
        fn parse_value(&self, s: &str) -> Result<T, String>;
    }

    impl<T: ValueEnum> ViaValueEnum<T> for &&Parse<T> {
        fn parse_value(&self, s: &str) -> Result<T, String> {
            T::from_str(s, false)
        }
    }

    pub trait ViaFromStr<T> {
        fn parse_value(&self, s: &str) -> Result<T, String>;
    }

    impl<T: FromStr> ViaFromStr<T> for &Parse<T>
    where
        T::Err: std::fmt::Display,
    {
        fn parse_value(&self, s: &str) -> Result<T, String> {
            T::from_str(s).map_err(|e| format!("invalid value '{s}': {e}"))
        }
    }

    /// The raw strings for an argument: from the command line, else the environment, else the string default.
    fn raw<'a>(m: &'a ArgMatches, id: &str, env: Option<&str>, default: Option<&'a str>) -> Option<Vec<String>> {
        if let Some(v) = m.raw_values(id) {
            return Some(v.to_vec());
        }
        if let Some(value) = env.and_then(|e| std::env::var(e).ok()).filter(|v| !v.is_empty()) {
            return Some(vec![value]);
        }
        default.map(|d| vec![d.to_string()])
    }

    fn convert<T>(id: &str, s: &str, f: &impl Fn(&str) -> Result<T, String>) -> Result<T, Error> {
        f(s).map_err(|e| Error::invalid_value(id, &e))
    }

    pub fn one<T>(
        m: &ArgMatches,
        id: &str,
        env: Option<&str>,
        default: Option<&str>,
        f: impl Fn(&str) -> Result<T, String>,
    ) -> Result<T, Error> {
        match raw(m, id, env, default).and_then(|v| v.into_iter().next()) {
            Some(s) => convert(id, &s, &f),
            None => Err(Error::missing_required(id)),
        }
    }

    pub fn opt<T>(
        m: &ArgMatches,
        id: &str,
        env: Option<&str>,
        default: Option<&str>,
        f: impl Fn(&str) -> Result<T, String>,
    ) -> Result<Option<T>, Error> {
        match raw(m, id, env, default).and_then(|v| v.into_iter().next()) {
            Some(s) => convert(id, &s, &f).map(Some),
            None => Ok(None),
        }
    }

    pub fn many<T>(
        m: &ArgMatches,
        id: &str,
        env: Option<&str>,
        default: Option<&str>,
        f: impl Fn(&str) -> Result<T, String>,
    ) -> Result<Vec<T>, Error> {
        raw(m, id, env, default).unwrap_or_default().iter().map(|s| convert(id, s, &f)).collect()
    }

    pub fn opt_many<T>(
        m: &ArgMatches,
        id: &str,
        env: Option<&str>,
        default: Option<&str>,
        f: impl Fn(&str) -> Result<T, String>,
    ) -> Result<Option<Vec<T>>, Error> {
        match raw(m, id, env, default) {
            Some(v) => v.iter().map(|s| convert(id, s, &f)).collect::<Result<Vec<T>, Error>>().map(Some),
            None => Ok(None),
        }
    }

    /// A switch: present on the command line, or its environment variable is a true-ish value.
    pub fn flag(m: &ArgMatches, id: &str, env: Option<&str>) -> bool {
        if m.get_flag(id) {
            return true;
        }
        env.and_then(|e| std::env::var(e).ok()).is_some_and(|v| {
            !matches!(v.trim().to_ascii_lowercase().as_str(), "" | "0" | "false" | "no" | "off" | "n" | "f")
        })
    }

    pub fn count(m: &ArgMatches, id: &str) -> u8 {
        m.get_count(id)
    }
}
