//! Parsing a command line against a `Command` into `ArgMatches`.

use crate::builder::{Arg, ArgAction, Command};
use crate::error::{Error, ErrorKind};
use std::collections::HashMap;
use std::ffi::OsString;

#[derive(Debug, Clone, Default)]
pub struct ArgMatches {
    values: HashMap<String, Vec<String>>,
    counts: HashMap<String, u8>,
    subcommand: Option<(String, Box<ArgMatches>)>,
}

impl ArgMatches {
    pub fn raw_values(&self, id: &str) -> Option<&[String]> {
        self.values.get(id).map(Vec::as_slice)
    }

    pub fn contains_id(&self, id: &str) -> bool {
        self.values.contains_key(id) || self.counts.contains_key(id)
    }

    pub fn get_flag(&self, id: &str) -> bool {
        self.counts.get(id).is_some_and(|c| *c > 0)
    }

    pub fn get_count(&self, id: &str) -> u8 {
        self.counts.get(id).copied().unwrap_or(0)
    }

    /// The first value. Values are kept as text, so only `String` (and `str` through `get_raw`) comes back.
    pub fn get_one<T: std::any::Any + Clone + Send + Sync + 'static>(&self, id: &str) -> Option<&T> {
        self.values.get(id)?.first().and_then(|s| (s as &dyn std::any::Any).downcast_ref::<T>())
    }

    pub fn get_many<T: std::any::Any + Clone + Send + Sync + 'static>(
        &self,
        id: &str,
    ) -> Option<impl Iterator<Item = &T>> {
        self.values.get(id).map(|v| v.iter().filter_map(|s| (s as &dyn std::any::Any).downcast_ref::<T>()))
    }

    pub fn get_raw(&self, id: &str) -> Option<impl Iterator<Item = &str>> {
        self.values.get(id).map(|v| v.iter().map(String::as_str))
    }

    pub fn value_of(&self, id: &str) -> Option<&str> {
        self.values.get(id)?.first().map(String::as_str)
    }

    pub fn subcommand(&self) -> Option<(&str, &ArgMatches)> {
        self.subcommand.as_ref().map(|(n, m)| (n.as_str(), m.as_ref()))
    }

    pub fn subcommand_name(&self) -> Option<&str> {
        self.subcommand.as_ref().map(|(n, _)| n.as_str())
    }

    pub fn subcommand_matches(&self, name: &str) -> Option<&ArgMatches> {
        self.subcommand.as_ref().filter(|(n, _)| n == name).map(|(_, m)| m.as_ref())
    }
}

pub(crate) fn parse(cmd: &Command, args: Vec<OsString>) -> Result<ArgMatches, Error> {
    let mut args = args.into_iter();
    let bin = args.next().map(|a| a.to_string_lossy().into_owned()).unwrap_or_else(|| cmd.name.clone());
    let bin = cmd.bin_name.clone().unwrap_or_else(|| {
        std::path::Path::new(&bin).file_stem().map_or(cmd.name.clone(), |s| s.to_string_lossy().into_owned())
    });
    let tokens: Vec<String> = args
        .map(|a| {
            a.into_string()
                .map_err(|_| Error::raw(ErrorKind::InvalidUtf8, "invalid UTF-8 was detected in one or more arguments"))
        })
        .collect::<Result<_, _>>()?;
    let mut globals = Vec::new();
    let mut matches = level(cmd, &tokens, &bin, &mut globals)?;
    // Global values found in subcommands also belong to the top level, where derived structs read them.
    for (id, v) in globals {
        matches.values.entry(id).or_insert(v);
    }
    Ok(matches)
}

fn find_long<'a>(args: &'a [Arg], name: &str) -> Option<&'a Arg> {
    args.iter().find(|a| a.long.as_deref() == Some(name) || a.aliases.iter().any(|x| x == name))
}

fn find_short(args: &[Arg], c: char) -> Option<&Arg> {
    args.iter().find(|a| a.short == Some(c))
}

fn level(
    cmd: &Command,
    tokens: &[String],
    path: &str,
    globals: &mut Vec<(String, Vec<String>)>,
) -> Result<ArgMatches, Error> {
    let usage = || cmd.usage(path);
    let fail = |e: Error| e.with_usage(usage());
    let mut m = ArgMatches::default();
    if cmd.arg_required_else_help && tokens.is_empty() {
        return Err(Error::raw(ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand, cmd.help_text(path)));
    }
    let positionals: Vec<&Arg> = cmd.args.iter().filter(|a| a.is_positional() && !a.last).collect();
    let last = cmd.args.iter().find(|a| a.last);
    let mut next_positional = 0usize;
    let mut i = 0;
    let store = |m: &mut ArgMatches, arg: &Arg, value: String| {
        let entry = m.values.entry(arg.id.clone()).or_default();
        // A single-valued option given twice keeps the last value, as clap does.
        if arg.action == ArgAction::Set && arg.num_args.is_none() {
            entry.clear();
        }
        entry.push(value);
    };
    while i < tokens.len() {
        let t = &tokens[i];
        i += 1;
        if t == "--" {
            let rest = tokens[i..].to_vec();
            match last.or_else(|| positionals.get(next_positional).copied()) {
                Some(arg) => m.values.entry(arg.id.clone()).or_default().extend(rest),
                None if rest.is_empty() => {}
                None => {
                    return Err(fail(Error::raw(
                        ErrorKind::UnknownArgument,
                        format!("unexpected argument '{}' found", rest[0]),
                    )));
                }
            }
            break;
        }
        let (arg, inline): (Option<&Arg>, Option<String>) = if let Some(body) = t.strip_prefix("--") {
            let (name, value) = match body.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (body, None),
            };
            match find_long(&cmd.args, name) {
                Some(a) => (Some(a), value),
                None if name == "help" => return Err(Error::raw(ErrorKind::DisplayHelp, cmd.help_text(path))),
                None if name == "version" && cmd.version.is_some() => {
                    return Err(Error::raw(ErrorKind::DisplayVersion, cmd.render_version()));
                }
                None => {
                    return Err(fail(Error::raw(
                        ErrorKind::UnknownArgument,
                        format!("unexpected argument '{t}' found"),
                    )));
                }
            }
        } else if t.len() > 1 && t.starts_with('-') && t.parse::<f64>().is_err() {
            let chars: Vec<char> = t[1..].chars().collect();
            let mut k = 0;
            let mut found = None;
            while k < chars.len() {
                let c = chars[k];
                k += 1;
                let Some(a) = find_short(&cmd.args, c) else {
                    if c == 'h' {
                        return Err(Error::raw(ErrorKind::DisplayHelp, cmd.help_text(path)));
                    }
                    if c == 'V' && cmd.version.is_some() {
                        return Err(Error::raw(ErrorKind::DisplayVersion, cmd.render_version()));
                    }
                    return Err(fail(Error::raw(
                        ErrorKind::UnknownArgument,
                        format!("unexpected argument '-{c}' found"),
                    )));
                };
                if a.takes_value() {
                    let rest: String = chars[k..].iter().collect();
                    let rest = rest.strip_prefix('=').map(str::to_string).unwrap_or(rest);
                    found = Some((a, if rest.is_empty() { None } else { Some(rest) }));
                    break;
                }
                // Flags can be bundled: -abc.
                flag(&mut m, a);
            }
            match found {
                Some((a, v)) => (Some(a), v),
                None => continue,
            }
        } else {
            (None, None)
        };
        match arg {
            Some(a) if !a.takes_value() => {
                if inline.is_some() {
                    return Err(fail(Error::raw(ErrorKind::TooManyValues, format!("unexpected value for '{t}'"))));
                }
                flag(&mut m, a);
            }
            Some(a) => {
                let wanted = a.num_args.map_or(1, |(min, _)| min.max(1));
                let mut values: Vec<String> = inline.into_iter().collect();
                while values.len() < wanted {
                    match tokens.get(i) {
                        Some(v) if !(v.starts_with('-') && v.len() > 1 && v.parse::<f64>().is_err()) => {
                            values.push(v.clone());
                            i += 1;
                        }
                        _ => {
                            let shown = a
                                .long
                                .as_ref()
                                .map_or_else(|| format!("-{}", a.short.unwrap_or('?')), |l| format!("--{l}"));
                            return Err(fail(Error::raw(
                                ErrorKind::TooFewValues,
                                format!("a value is required for '{shown}' but none was supplied"),
                            )));
                        }
                    }
                }
                if !a.possible.is_empty() {
                    for v in &values {
                        if !a.possible.contains(v) {
                            return Err(fail(Error::raw(
                                ErrorKind::InvalidValue,
                                format!("invalid value '{v}' [possible values: {}]", a.possible.join(", ")),
                            )));
                        }
                    }
                }
                if a.action == ArgAction::Append || a.num_args.is_some() {
                    m.values.entry(a.id.clone()).or_default().extend(values);
                } else {
                    for v in values {
                        store(&mut m, a, v);
                    }
                }
                if a.global {
                    globals.push((a.id.clone(), m.values[&a.id].clone()));
                }
            }
            None => {
                // A positional token: a subcommand when nothing positional is pending, else the next positional.
                if next_positional >= positionals.len() || positionals.is_empty() {
                    if let Some(sub) = cmd.find_subcommand(t) {
                        let mut sub_cmd = sub.clone();
                        for g in cmd.args.iter().filter(|a| a.global) {
                            if !sub_cmd.args.iter().any(|a| a.id == g.id) {
                                sub_cmd.args.push(g.clone());
                            }
                        }
                        let sm = level(&sub_cmd, &tokens[i..], &format!("{path} {}", sub.name), globals)?;
                        m.subcommand = Some((sub.name.clone(), Box::new(sm)));
                        break;
                    }
                    if t == "help" && !cmd.subcommands.is_empty() {
                        let target = tokens.get(i).and_then(|n| cmd.find_subcommand(n));
                        let text = match target {
                            Some(s) => s.help_text(&format!("{path} {}", s.name)),
                            None => cmd.help_text(path),
                        };
                        return Err(Error::raw(ErrorKind::DisplayHelp, text));
                    }
                }
                match positionals.get(next_positional) {
                    Some(arg) => {
                        m.values.entry(arg.id.clone()).or_default().push(t.clone());
                        // A Vec positional takes every remaining positional token.
                        if arg.action != ArgAction::Append {
                            next_positional += 1;
                        }
                    }
                    None => {
                        let what = if cmd.subcommands.is_empty() {
                            format!("unexpected argument '{t}' found")
                        } else {
                            format!("unrecognized subcommand '{t}'")
                        };
                        let kind = if cmd.subcommands.is_empty() {
                            ErrorKind::UnknownArgument
                        } else {
                            ErrorKind::InvalidSubcommand
                        };
                        return Err(fail(Error::raw(kind, what)));
                    }
                }
            }
        }
    }
    for a in &cmd.args {
        if a.required
            && !m.values.contains_key(&a.id)
            && a.default.is_none()
            && a.env.as_ref().is_none_or(|e| std::env::var(e).is_err())
        {
            let name = if a.is_positional() { format!("<{}>", a.id.to_uppercase()) } else { a.display_long() };
            return Err(fail(Error::raw(
                ErrorKind::MissingRequiredArgument,
                format!("the following required arguments were not provided:\n  {name}"),
            )));
        }
    }
    if cmd.subcommand_required && m.subcommand.is_none() && !cmd.subcommands.is_empty() {
        return Err(Error::raw(ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand, cmd.help_text(path)));
    }
    Ok(m)
}

fn flag(m: &mut ArgMatches, a: &Arg) {
    let c = m.counts.entry(a.id.clone()).or_insert(0);
    *c = match a.action {
        ArgAction::SetFalse => 0,
        ArgAction::Count => c.saturating_add(1),
        _ => 1,
    };
}

impl Arg {
    fn display_long(&self) -> String {
        match (&self.long, self.short) {
            (Some(l), _) => format!("--{l} <{}>", self.id.to_uppercase()),
            (None, Some(c)) => format!("-{c} <{}>", self.id.to_uppercase()),
            _ => format!("<{}>", self.id.to_uppercase()),
        }
    }
}
