//! The builder model: Command, Arg, ArgAction, PossibleValue, and help text.

use std::fmt::Write as _;

/// What an argument does when it appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ArgAction {
    Set,
    Append,
    SetTrue,
    SetFalse,
    Count,
    Help,
    Version,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PossibleValue {
    name: String,
    help: Option<String>,
    aliases: Vec<String>,
    hide: bool,
}

impl PossibleValue {
    pub fn new(name: impl Into<String>) -> PossibleValue {
        PossibleValue { name: name.into(), help: None, aliases: Vec::new(), hide: false }
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn alias(mut self, alias: impl Into<String>) -> Self {
        self.aliases.push(alias.into());
        self
    }

    pub fn hide(mut self, hide: bool) -> Self {
        self.hide = hide;
        self
    }

    pub fn get_name(&self) -> &str {
        &self.name
    }

    pub fn get_help(&self) -> Option<&str> {
        self.help.as_deref()
    }

    pub fn is_hide_set(&self) -> bool {
        self.hide
    }

    pub fn matches(&self, value: &str, ignore_case: bool) -> bool {
        let eq = |a: &str| if ignore_case { a.eq_ignore_ascii_case(value) } else { a == value };
        eq(&self.name) || self.aliases.iter().any(|a| eq(a))
    }
}

#[derive(Debug, Clone)]
pub struct Arg {
    pub(crate) id: String,
    pub(crate) long: Option<String>,
    pub(crate) short: Option<char>,
    pub(crate) help: Option<String>,
    pub(crate) action: ArgAction,
    pub(crate) num_args: Option<(usize, usize)>,
    pub(crate) default: Option<String>,
    pub(crate) env: Option<String>,
    pub(crate) required: bool,
    pub(crate) global: bool,
    pub(crate) last: bool,
    pub(crate) hide: bool,
    pub(crate) value_name: Option<String>,
    pub(crate) possible: Vec<String>,
    pub(crate) aliases: Vec<String>,
}

impl Arg {
    pub fn new(id: impl Into<String>) -> Arg {
        Arg {
            id: id.into(),
            long: None,
            short: None,
            help: None,
            action: ArgAction::Set,
            num_args: None,
            default: None,
            env: None,
            required: false,
            global: false,
            last: false,
            hide: false,
            value_name: None,
            possible: Vec::new(),
            aliases: Vec::new(),
        }
    }

    pub fn long(mut self, long: impl Into<String>) -> Self {
        self.long = Some(long.into());
        self
    }

    pub fn short(mut self, short: char) -> Self {
        self.short = Some(short);
        self
    }

    pub fn alias(mut self, alias: impl Into<String>) -> Self {
        self.aliases.push(alias.into());
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        let h = help.into();
        self.help = if h.is_empty() { None } else { Some(h) };
        self
    }

    pub fn long_help(self, help: impl Into<String>) -> Self {
        self.help(help)
    }

    pub fn action(mut self, action: ArgAction) -> Self {
        self.action = action;
        self
    }

    /// Exactly `n` values per occurrence.
    pub fn num_args(mut self, n: usize) -> Self {
        self.num_args = Some((n, n));
        self
    }

    pub fn num_args_range(mut self, min: usize, max: usize) -> Self {
        self.num_args = Some((min, max));
        self
    }

    pub fn default_value(mut self, value: impl Into<String>) -> Self {
        self.default = Some(value.into());
        self
    }

    pub fn env(mut self, name: impl Into<String>) -> Self {
        self.env = Some(name.into());
        self
    }

    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    pub fn global(mut self, global: bool) -> Self {
        self.global = global;
        self
    }

    pub fn last(mut self, last: bool) -> Self {
        self.last = last;
        self
    }

    pub fn hide(mut self, hide: bool) -> Self {
        self.hide = hide;
        self
    }

    pub fn value_name(mut self, name: impl Into<String>) -> Self {
        self.value_name = Some(name.into());
        self
    }

    pub fn value_parser<I, S>(mut self, values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.possible = values.into_iter().map(Into::into).collect();
        self
    }

    pub fn get_id(&self) -> &str {
        &self.id
    }

    pub fn get_long(&self) -> Option<&str> {
        self.long.as_deref()
    }

    pub fn get_short(&self) -> Option<char> {
        self.short
    }

    pub fn get_help(&self) -> Option<&str> {
        self.help.as_deref()
    }

    pub fn is_positional(&self) -> bool {
        self.long.is_none() && self.short.is_none()
    }

    pub(crate) fn takes_value(&self) -> bool {
        matches!(self.action, ArgAction::Set | ArgAction::Append)
    }

    fn display(&self) -> String {
        let name = self.value_name.clone().unwrap_or_else(|| self.id.to_uppercase());
        if self.is_positional() {
            let dots = if self.action == ArgAction::Append { "..." } else { "" };
            return if self.required { format!("<{name}>{dots}") } else { format!("[{name}]{dots}") };
        }
        let mut s = String::new();
        match (self.short, &self.long) {
            (Some(c), Some(l)) => write!(s, "-{c}, --{l}").unwrap(),
            (Some(c), None) => write!(s, "-{c}").unwrap(),
            (None, Some(l)) => write!(s, "    --{l}").unwrap(),
            (None, None) => {}
        }
        if self.takes_value() {
            let n = self.num_args.map_or(1, |(min, _)| min.max(1));
            for _ in 0..n {
                write!(s, " <{name}>").unwrap();
            }
        }
        s
    }
}

#[derive(Debug, Clone, Default)]
pub struct Command {
    pub(crate) name: String,
    pub(crate) bin_name: Option<String>,
    pub(crate) about: Option<String>,
    pub(crate) long_about: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) args: Vec<Arg>,
    pub(crate) subcommands: Vec<Command>,
    pub(crate) subcommand_required: bool,
    pub(crate) arg_required_else_help: bool,
    pub(crate) hide: bool,
    pub(crate) aliases: Vec<String>,
}

impl Command {
    pub fn new(name: impl Into<String>) -> Command {
        Command { name: name.into(), ..Command::default() }
    }

    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    pub fn bin_name(mut self, name: impl Into<String>) -> Self {
        self.bin_name = Some(name.into());
        self
    }

    pub fn about(mut self, about: impl Into<String>) -> Self {
        let a = about.into();
        self.about = if a.is_empty() { None } else { Some(a) };
        self
    }

    pub fn long_about(mut self, about: impl Into<String>) -> Self {
        self.long_about = Some(about.into());
        self
    }

    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.version = Some(version.into());
        self
    }

    pub fn arg(mut self, arg: Arg) -> Self {
        // A later definition with the same id replaces the earlier one, as when a derive overrides a field.
        self.args.retain(|a| a.id != arg.id);
        self.args.push(arg);
        self
    }

    pub fn args<I: IntoIterator<Item = Arg>>(mut self, args: I) -> Self {
        for a in args {
            self = self.arg(a);
        }
        self
    }

    pub fn subcommand(mut self, sub: Command) -> Self {
        self.subcommands.push(sub);
        self
    }

    pub fn subcommands<I: IntoIterator<Item = Command>>(mut self, subs: I) -> Self {
        self.subcommands.extend(subs);
        self
    }

    pub fn subcommand_required(mut self, on: bool) -> Self {
        self.subcommand_required = on;
        self
    }

    pub fn arg_required_else_help(mut self, on: bool) -> Self {
        self.arg_required_else_help = on;
        self
    }

    pub fn hide(mut self, on: bool) -> Self {
        self.hide = on;
        self
    }

    pub fn alias(mut self, alias: impl Into<String>) -> Self {
        self.aliases.push(alias.into());
        self
    }

    pub fn get_name(&self) -> &str {
        &self.name
    }

    pub fn get_about(&self) -> Option<&str> {
        self.about.as_deref()
    }

    pub fn get_version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub fn get_arguments(&self) -> impl Iterator<Item = &Arg> {
        self.args.iter()
    }

    pub fn get_subcommands(&self) -> impl Iterator<Item = &Command> {
        self.subcommands.iter()
    }

    pub fn find_subcommand(&self, name: &str) -> Option<&Command> {
        self.subcommands.iter().find(|s| s.name == name || s.aliases.iter().any(|a| a == name))
    }

    pub fn get_matches(self) -> crate::ArgMatches {
        self.try_get_matches().unwrap_or_else(|e| e.exit())
    }

    pub fn try_get_matches(self) -> Result<crate::ArgMatches, crate::Error> {
        self.try_get_matches_from(std::env::args_os())
    }

    pub fn get_matches_from<I, T>(self, args: I) -> crate::ArgMatches
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        self.try_get_matches_from(args).unwrap_or_else(|e| e.exit())
    }

    pub fn try_get_matches_from<I, T>(self, args: I) -> Result<crate::ArgMatches, crate::Error>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone,
    {
        crate::parse::parse(&self, args.into_iter().map(Into::into).collect())
    }

    pub(crate) fn usage(&self, path: &str) -> String {
        let mut u = format!("Usage: {path}");
        if self.args.iter().any(|a| !a.is_positional() && !a.hide) {
            u.push_str(" [OPTIONS]");
        }
        for a in self.args.iter().filter(|a| a.is_positional() && !a.hide) {
            if a.last {
                write!(u, " [-- <{}>...]", a.id.to_uppercase()).unwrap();
            } else {
                write!(u, " {}", a.display()).unwrap();
            }
        }
        if !self.subcommands.is_empty() {
            u.push_str(if self.subcommand_required { " <COMMAND>" } else { " [COMMAND]" });
        }
        u
    }

    pub(crate) fn help_text(&self, path: &str) -> String {
        let mut out = String::new();
        if let Some(a) = self.long_about.as_ref().or(self.about.as_ref()) {
            writeln!(out, "{a}\n").unwrap();
        }
        writeln!(out, "{}", self.usage(path)).unwrap();
        let visible_subs: Vec<&Command> = self.subcommands.iter().filter(|s| !s.hide).collect();
        if !visible_subs.is_empty() {
            out.push_str("\nCommands:\n");
            let width = visible_subs.iter().map(|s| s.name.len()).chain(["help".len()]).max().unwrap_or(4);
            for s in &visible_subs {
                writeln!(out, "  {:width$}  {}", s.name, s.about.as_deref().unwrap_or("")).unwrap();
            }
            writeln!(out, "  {:width$}  Print this message or the help of the given subcommand(s)", "help").unwrap();
        }
        let positionals: Vec<&Arg> = self.args.iter().filter(|a| a.is_positional() && !a.hide).collect();
        if !positionals.is_empty() {
            out.push_str("\nArguments:\n");
            let rows: Vec<(String, String)> =
                positionals.iter().map(|a| (a.display(), a.help.clone().unwrap_or_default())).collect();
            let width = rows.iter().map(|r| r.0.len()).max().unwrap_or(0);
            for (l, h) in rows {
                writeln!(out, "  {l:width$}  {h}").unwrap();
            }
        }
        out.push_str("\nOptions:\n");
        let mut rows: Vec<(String, String)> = self
            .args
            .iter()
            .filter(|a| !a.is_positional() && !a.hide)
            .map(|a| {
                let mut h = a.help.clone().unwrap_or_default();
                if let Some(e) = &a.env {
                    write!(h, " [env: {e}=]").unwrap();
                }
                if let Some(d) = &a.default {
                    write!(h, " [default: {d}]").unwrap();
                }
                if !a.possible.is_empty() {
                    write!(h, " [possible values: {}]", a.possible.join(", ")).unwrap();
                }
                (a.display(), h.trim().to_string())
            })
            .collect();
        rows.push(("-h, --help".into(), "Print help".into()));
        if self.version.is_some() {
            rows.push(("-V, --version".into(), "Print version".into()));
        }
        let width = rows.iter().map(|r| r.0.len()).max().unwrap_or(0);
        for (l, h) in rows {
            writeln!(out, "  {l:width$}  {h}").unwrap();
        }
        out
    }

    pub fn render_help(&mut self) -> String {
        self.help_text(&self.bin_name.clone().unwrap_or_else(|| self.name.clone()))
    }

    pub fn render_usage(&mut self) -> String {
        self.usage(&self.bin_name.clone().unwrap_or_else(|| self.name.clone()))
    }

    pub fn print_help(&mut self) -> std::io::Result<()> {
        use std::io::Write;
        let text = self.render_help();
        let mut o = std::io::stdout();
        o.write_all(text.as_bytes())?;
        o.flush()
    }

    pub fn render_version(&self) -> String {
        format!("{} {}\n", self.name, self.version.as_deref().unwrap_or(""))
    }
}
