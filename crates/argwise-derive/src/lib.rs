//! The `Parser`, `Args`, `Subcommand` and `ValueEnum` derives for Cascade's own clap, written on the bare
//! `proc_macro` API: a small token reader for structs and enums, attribute options, and generated code built as text.

use proc_macro::{Delimiter, TokenStream, TokenTree};
use std::fmt::Write as _;

#[proc_macro_derive(Parser, attributes(command, arg, clap, value))]
pub fn derive_parser(input: TokenStream) -> TokenStream {
    run(input, Kind::Parser)
}

#[proc_macro_derive(Args, attributes(command, arg, clap, value))]
pub fn derive_args(input: TokenStream) -> TokenStream {
    run(input, Kind::Args)
}

#[proc_macro_derive(Subcommand, attributes(command, arg, clap, value))]
pub fn derive_subcommand(input: TokenStream) -> TokenStream {
    run(input, Kind::Subcommand)
}

#[proc_macro_derive(ValueEnum, attributes(command, arg, clap, value))]
pub fn derive_value_enum(input: TokenStream) -> TokenStream {
    run(input, Kind::ValueEnum)
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Parser,
    Args,
    Subcommand,
    ValueEnum,
}

fn run(input: TokenStream, kind: Kind) -> TokenStream {
    match item(input).and_then(|it| generate(&it, kind)) {
        Ok(code) => code.parse().unwrap_or_else(|e| error(&format!("clap derive produced invalid code: {e}"))),
        Err(e) => error(&e),
    }
}

fn error(message: &str) -> TokenStream {
    format!("::core::compile_error!({message:?});").parse().expect("compile_error parses")
}

/// One `#[...]` attribute group: its name (`arg`, `command`, `value`, `clap`, `doc`) and its options.
#[derive(Default, Clone)]
struct Attrs {
    doc: Vec<String>,
    opts: Vec<(String, Option<String>)>,
}

impl Attrs {
    fn flag(&self, key: &str) -> bool {
        self.opts.iter().any(|(k, v)| k == key && v.as_deref().is_none_or(|v| v.trim() == "true"))
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.opts.iter().rev().find(|(k, _)| k == key).and_then(|(_, v)| v.as_deref())
    }

    fn has(&self, key: &str) -> bool {
        self.opts.iter().any(|(k, _)| k == key)
    }

    /// Doc comment text: the first paragraph as one line, as clap's `about`/`help`.
    fn doc_text(&self) -> String {
        let mut lines: Vec<&str> = Vec::new();
        for l in &self.doc {
            let t = l.trim();
            if t.is_empty() && !lines.is_empty() {
                break;
            }
            if !t.is_empty() {
                lines.push(t);
            }
        }
        let text = lines.join(" ");
        // clap drops a trailing period on single-sentence help.
        match text.strip_suffix('.') {
            Some(s) if !s.contains(". ") => s.to_string(),
            _ => text,
        }
    }
}

struct Field {
    name: String,
    ty: Vec<TokenTree>,
    attrs: Attrs,
}

enum Shape {
    Unit,
    Named(Vec<Field>),
    Tuple(Vec<Field>),
}

struct Variant {
    name: String,
    shape: Shape,
    attrs: Attrs,
}

enum Body {
    Struct(Shape),
    Enum(Vec<Variant>),
}

struct Item {
    name: String,
    attrs: Attrs,
    body: Body,
}

fn string_literal(lit: &str) -> Option<String> {
    // Handles "..." and r"..." / r#"..."# literals well enough for doc comments and option values.
    let s = lit.trim();
    if let Some(rest) = s.strip_prefix('r') {
        let hashes = rest.chars().take_while(|c| *c == '#').count();
        let inner = &rest[hashes..];
        return inner.strip_prefix('"').and_then(|x| x.get(..x.len().checked_sub(1 + hashes)?)).map(str::to_string);
    }
    let inner = s.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('0') => out.push('\0'),
            Some('\\') => out.push('\\'),
            Some('"') => out.push('"'),
            Some('\'') => out.push('\''),
            Some('u') => {
                let hex: String = chars.by_ref().skip(1).take_while(|c| *c != '}').collect();
                if let Some(ch) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    out.push(ch);
                }
            }
            Some('\n') => {
                for c in chars.by_ref() {
                    if !c.is_whitespace() {
                        out.push(c);
                        break;
                    }
                }
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    Some(out)
}

/// Splits tokens at top-level commas, treating `<` `>` as brackets (generic arguments contain commas).
fn split_commas(tokens: &[TokenTree]) -> Vec<Vec<TokenTree>> {
    let mut out = vec![Vec::new()];
    let mut angle = 0i32;
    for t in tokens {
        if let TokenTree::Punct(p) = t {
            match p.as_char() {
                '<' => angle += 1,
                '>' if angle > 0 => angle -= 1,
                ',' if angle == 0 => {
                    out.push(Vec::new());
                    continue;
                }
                _ => {}
            }
        }
        out.last_mut().expect("a part exists").push(t.clone());
    }
    out.retain(|p| !p.is_empty());
    out
}

fn tokens_text(tokens: &[TokenTree]) -> String {
    tokens.iter().cloned().collect::<TokenStream>().to_string()
}

/// Reads the attribute at `tokens[i]` (`#` then `[...]`) into `attrs`. Returns false when it is not one.
fn read_attr(tokens: &[TokenTree], i: &mut usize, attrs: &mut Attrs) -> bool {
    let (Some(TokenTree::Punct(p)), Some(TokenTree::Group(g))) = (tokens.get(*i), tokens.get(*i + 1)) else {
        return false;
    };
    if p.as_char() != '#' || g.delimiter() != Delimiter::Bracket {
        return false;
    }
    *i += 2;
    let inner: Vec<TokenTree> = g.stream().into_iter().collect();
    let Some(TokenTree::Ident(name)) = inner.first() else { return true };
    let name = name.to_string();
    if name == "doc" {
        if let Some(TokenTree::Literal(l)) = inner.get(2)
            && let Some(s) = string_literal(&l.to_string())
        {
            attrs.doc.push(s);
        }
        return true;
    }
    if !matches!(name.as_str(), "arg" | "command" | "clap" | "value") {
        return true;
    }
    if let Some(TokenTree::Group(args)) = inner.get(1) {
        let list: Vec<TokenTree> = args.stream().into_iter().collect();
        for part in split_commas(&list) {
            let key = match part.first() {
                Some(TokenTree::Ident(k)) => k.to_string(),
                _ => continue,
            };
            let value = match part.get(1) {
                Some(TokenTree::Punct(p)) if p.as_char() == '=' => Some(tokens_text(&part[2..])),
                Some(TokenTree::Group(g)) => Some(g.stream().to_string()),
                _ => None,
            };
            attrs.opts.push((key, value));
        }
    }
    true
}

fn skip_vis(tokens: &[TokenTree], i: &mut usize) {
    if let Some(TokenTree::Ident(id)) = tokens.get(*i)
        && id.to_string() == "pub"
    {
        *i += 1;
        if let Some(TokenTree::Group(g)) = tokens.get(*i)
            && g.delimiter() == Delimiter::Parenthesis
        {
            *i += 1;
        }
    }
}

fn fields(group: &proc_macro::Group, named: bool) -> Result<Vec<Field>, String> {
    let tokens: Vec<TokenTree> = group.stream().into_iter().collect();
    let mut out = Vec::new();
    for (n, part) in split_commas(&tokens).into_iter().enumerate() {
        let mut i = 0;
        let mut attrs = Attrs::default();
        while read_attr(&part, &mut i, &mut attrs) {}
        skip_vis(&part, &mut i);
        let name = if named {
            let Some(TokenTree::Ident(id)) = part.get(i) else { return Err("expected a field name".into()) };
            // name and ':'
            i += 2;
            id.to_string().trim_start_matches("r#").to_string()
        } else {
            n.to_string()
        };
        out.push(Field { name, ty: part[i.min(part.len())..].to_vec(), attrs });
    }
    Ok(out)
}

fn item(input: TokenStream) -> Result<Item, String> {
    let tokens: Vec<TokenTree> = input.into_iter().collect();
    let mut i = 0;
    let mut attrs = Attrs::default();
    while read_attr(&tokens, &mut i, &mut attrs) {}
    skip_vis(&tokens, &mut i);
    let Some(TokenTree::Ident(kw)) = tokens.get(i) else { return Err("expected struct or enum".into()) };
    let kw = kw.to_string();
    let Some(TokenTree::Ident(name)) = tokens.get(i + 1) else { return Err("expected a type name".into()) };
    let name = name.to_string();
    if matches!(tokens.get(i + 2), Some(TokenTree::Punct(p)) if p.as_char() == '<') {
        return Err("clap derives here do not support generic types".into());
    }
    let group = tokens[i + 2..].iter().find_map(|t| match t {
        TokenTree::Group(g) if g.delimiter() != Delimiter::Bracket => Some(g.clone()),
        _ => None,
    });
    let body = match (kw.as_str(), group) {
        ("struct", None) => Body::Struct(Shape::Unit),
        ("struct", Some(g)) if g.delimiter() == Delimiter::Brace => Body::Struct(Shape::Named(fields(&g, true)?)),
        ("struct", Some(g)) => Body::Struct(Shape::Tuple(fields(&g, false)?)),
        ("enum", Some(g)) => {
            let list: Vec<TokenTree> = g.stream().into_iter().collect();
            let mut variants = Vec::new();
            for part in split_commas(&list) {
                let mut j = 0;
                let mut vattrs = Attrs::default();
                while read_attr(&part, &mut j, &mut vattrs) {}
                let Some(TokenTree::Ident(vname)) = part.get(j) else { return Err("expected a variant name".into()) };
                let shape = match part.get(j + 1) {
                    Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Brace => Shape::Named(fields(g, true)?),
                    Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis => {
                        Shape::Tuple(fields(g, false)?)
                    }
                    _ => Shape::Unit,
                };
                variants.push(Variant { name: vname.to_string(), shape, attrs: vattrs });
            }
            Body::Enum(variants)
        }
        _ => return Err("expected a struct or an enum".into()),
    };
    Ok(Item { name, attrs, body })
}

/// heck-style kebab case: `PhotosArgs` → `photos-args`, `Q8_0` → `q8-0`.
fn kebab(name: &str) -> String {
    let chars: Vec<char> = name.trim_start_matches("r#").chars().collect();
    let mut out = String::new();
    for (k, &c) in chars.iter().enumerate() {
        if c == '_' {
            if !out.ends_with('-') && !out.is_empty() {
                out.push('-');
            }
            continue;
        }
        if c.is_uppercase() && k > 0 {
            let prev = chars[k - 1];
            let next_lower = chars.get(k + 1).is_some_and(|n| n.is_lowercase());
            if (prev.is_lowercase() || prev.is_ascii_digit() || (prev.is_uppercase() && next_lower))
                && !out.ends_with('-')
            {
                out.push('-');
            }
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// What a field's type means to clap.
enum FieldType {
    Bool,
    One(String),
    Opt(String),
    Many(String),
    OptMany(String),
}

fn generic_inner(tokens: &[TokenTree], wrapper: &str) -> Option<Vec<TokenTree>> {
    // Accepts `Wrapper<..>` and paths ending in it (std::option::Option<..>).
    let pos = tokens.iter().position(|t| matches!(t, TokenTree::Ident(id) if id.to_string() == wrapper))?;
    if tokens[..pos].iter().any(|t| !matches!(t, TokenTree::Ident(_) | TokenTree::Punct(_))) {
        return None;
    }
    match tokens.get(pos + 1) {
        Some(TokenTree::Punct(p)) if p.as_char() == '<' => {}
        _ => return None,
    }
    match tokens.last() {
        Some(TokenTree::Punct(p)) if p.as_char() == '>' => {}
        _ => return None,
    }
    Some(tokens[pos + 2..tokens.len() - 1].to_vec())
}

fn field_type(ty: &[TokenTree]) -> FieldType {
    if tokens_text(ty).replace(' ', "") == "bool" {
        return FieldType::Bool;
    }
    if let Some(inner) = generic_inner(ty, "Option") {
        if let Some(inner2) = generic_inner(&inner, "Vec") {
            return FieldType::OptMany(tokens_text(&inner2));
        }
        return FieldType::Opt(tokens_text(&inner));
    }
    if let Some(inner) = generic_inner(ty, "Vec") {
        return FieldType::Many(tokens_text(&inner));
    }
    FieldType::One(tokens_text(ty))
}

fn quote(s: &str) -> String {
    format!("{s:?}")
}

fn opt_str(v: Option<&str>) -> String {
    match v {
        Some(s) => format!("::core::option::Option::Some({})", s),
        None => "::core::option::Option::None".into(),
    }
}

/// The argument definitions for named fields, chained onto `cmd`, and the expressions that read them back.
fn named_fields(fields: &[Field], m: &str) -> Result<(String, Vec<(String, String)>), String> {
    let mut defs = String::new();
    let mut values = Vec::new();
    for f in fields {
        let a = &f.attrs;
        let id = quote(&f.name);
        if a.has("subcommand") {
            let (inner, optional) = match generic_inner(&f.ty, "Option") {
                Some(t) => (tokens_text(&t), true),
                None => (tokens_text(&f.ty), false),
            };
            write!(
                defs,
                "let cmd = <{inner} as ::clap::Subcommand>::augment_subcommands(cmd).subcommand_required({});",
                !optional
            )
            .unwrap();
            let value = if optional {
                format!(
                    "match {m}.subcommand() {{ ::core::option::Option::Some(_) => ::core::option::Option::Some(<{inner} as ::clap::FromArgMatches>::from_arg_matches({m})?), ::core::option::Option::None => ::core::option::Option::None }}"
                )
            } else {
                format!("<{inner} as ::clap::FromArgMatches>::from_arg_matches({m})?")
            };
            values.push((f.name.clone(), value));
            continue;
        }
        if a.has("flatten") {
            let ty = tokens_text(&f.ty);
            write!(defs, "let cmd = <{ty} as ::clap::Args>::augment_args(cmd);").unwrap();
            values.push((f.name.clone(), format!("<{ty} as ::clap::FromArgMatches>::from_arg_matches({m})?")));
            continue;
        }
        if a.has("skip") {
            let value =
                a.get("skip").map(str::to_string).unwrap_or_else(|| "::core::default::Default::default()".into());
            values.push((f.name.clone(), value));
            continue;
        }
        let ft = field_type(&f.ty);
        let mut def = format!("::clap::Arg::new({id})");
        if a.has("long") {
            let long = a.get("long").and_then(string_literal).unwrap_or_else(|| f.name.replace('_', "-"));
            write!(def, ".long({})", quote(&long)).unwrap();
        }
        if a.has("short") {
            let short = a
                .get("short")
                .map(|s| s.trim().trim_matches('\'').chars().next().unwrap_or('?'))
                .unwrap_or_else(|| f.name.chars().next().unwrap_or('?'));
            write!(def, ".short({short:?})").unwrap();
        }
        let help = a.get("help").and_then(string_literal).unwrap_or_else(|| a.doc_text());
        write!(def, ".help({})", quote(&help)).unwrap();
        let default_str = a.get("default_value").map(str::to_string);
        if let Some(d) = &default_str {
            write!(def, ".default_value({d})").unwrap();
        }
        let env = a.get("env").map(str::to_string);
        if let Some(e) = &env {
            write!(def, ".env({e})").unwrap();
        }
        if a.flag("global") {
            def.push_str(".global(true)");
        }
        if a.flag("hide") {
            def.push_str(".hide(true)");
        }
        if a.flag("last") {
            def.push_str(".last(true)");
        }
        if let Some(n) = a.get("num_args") {
            match n.split_once("..=") {
                Some((lo, hi)) => write!(def, ".num_args_range({}, {})", lo.trim(), hi.trim()).unwrap(),
                None => write!(def, ".num_args({})", n.trim()).unwrap(),
            }
        }
        if let Some(v) = a.get("value_name") {
            write!(def, ".value_name({v})").unwrap();
        }
        let has_default = default_str.is_some() || a.has("default_value_t") || a.has("default_values_t");
        let parse = |inner: &str| {
            format!(
                "|s: &str| {{ #[allow(unused_imports)] use ::clap::__private::{{ViaValueEnum as _, ViaFromStr as _}}; (&&&::clap::__private::Parse::<{inner}>::new()).parse_value(s) }}"
            )
        };
        let env_arg = opt_str(env.as_deref());
        let default_arg = opt_str(default_str.as_deref());
        let value = match &ft {
            FieldType::Bool => {
                let action =
                    if a.get("action").is_some_and(|x| x.contains("SetFalse")) { "SetFalse" } else { "SetTrue" };
                write!(def, ".action(::clap::ArgAction::{action})").unwrap();
                if a.get("action").is_some_and(|x| x.contains("Count")) {
                    def.push_str(".action(::clap::ArgAction::Count)");
                }
                format!("::clap::__private::flag({m}, {id}, {env_arg})")
            }
            FieldType::One(inner) => {
                if !has_default {
                    def.push_str(".required(true)");
                }
                match a.get("default_value_t") {
                    Some(expr) => format!(
                        "match ::clap::__private::opt::<{inner}>({m}, {id}, {env_arg}, ::core::option::Option::None, {})? {{ ::core::option::Option::Some(v) => v, ::core::option::Option::None => ({expr}) }}",
                        parse(inner)
                    ),
                    None if a.has("default_value_t") => format!(
                        "match ::clap::__private::opt::<{inner}>({m}, {id}, {env_arg}, ::core::option::Option::None, {})? {{ ::core::option::Option::Some(v) => v, ::core::option::Option::None => ::core::default::Default::default() }}",
                        parse(inner)
                    ),
                    None => format!(
                        "::clap::__private::one::<{inner}>({m}, {id}, {env_arg}, {default_arg}, {})?",
                        parse(inner)
                    ),
                }
            }
            FieldType::Opt(inner) => {
                format!("::clap::__private::opt::<{inner}>({m}, {id}, {env_arg}, {default_arg}, {})?", parse(inner))
            }
            FieldType::Many(inner) => {
                def.push_str(".action(::clap::ArgAction::Append)");
                format!("::clap::__private::many::<{inner}>({m}, {id}, {env_arg}, {default_arg}, {})?", parse(inner))
            }
            FieldType::OptMany(inner) => {
                def.push_str(".action(::clap::ArgAction::Append)");
                format!(
                    "::clap::__private::opt_many::<{inner}>({m}, {id}, {env_arg}, {default_arg}, {})?",
                    parse(inner)
                )
            }
        };
        if a.flag("required") {
            def.push_str(".required(true)");
        }
        write!(defs, "let cmd = cmd.arg({def});").unwrap();
        values.push((f.name.clone(), value));
    }
    Ok((defs, values))
}

fn about_of(attrs: &Attrs) -> Option<String> {
    match attrs.opts.iter().rev().find(|(k, _)| k == "about") {
        Some((_, Some(v))) => Some(v.clone()),
        Some((_, None)) => {
            let doc = attrs.doc_text();
            Some(if doc.is_empty() { "::core::env!(\"CARGO_PKG_DESCRIPTION\")".into() } else { quote(&doc) })
        }
        None => {
            let doc = attrs.doc_text();
            if doc.is_empty() { None } else { Some(quote(&doc)) }
        }
    }
}

/// The command settings from `#[command(...)]`: name, version, about, hide.
fn command_settings(attrs: &Attrs, default_name: &str) -> String {
    let name = attrs.get("name").map(str::to_string).unwrap_or_else(|| quote(default_name));
    let mut s = format!("::clap::Command::new({name})");
    if attrs.has("version") {
        let v =
            attrs.get("version").map(str::to_string).unwrap_or_else(|| "::core::env!(\"CARGO_PKG_VERSION\")".into());
        write!(s, ".version({v})").unwrap();
    }
    if let Some(about) = about_of(attrs) {
        write!(s, ".about({about})").unwrap();
    }
    if let Some(l) = attrs.get("long_about") {
        write!(s, ".long_about({l})").unwrap();
    }
    if attrs.flag("hide") {
        s.push_str(".hide(true)");
    }
    if attrs.flag("arg_required_else_help") {
        s.push_str(".arg_required_else_help(true)");
    }
    if attrs.flag("subcommand_required") {
        s.push_str(".subcommand_required(true)");
    }
    s
}

fn construct(path: &str, values: &[(String, String)], named: bool) -> String {
    if named {
        let list: Vec<String> = values.iter().map(|(n, v)| format!("r#{n}: {v}")).collect();
        format!("{path} {{ {} }}", list.join(", "))
    } else {
        let list: Vec<String> = values.iter().map(|(_, v)| v.clone()).collect();
        format!("{path}({})", list.join(", "))
    }
}

fn generate(it: &Item, kind: Kind) -> Result<String, String> {
    let name = &it.name;
    let mut out = String::new();
    match (&it.body, kind) {
        (Body::Struct(shape), Kind::Parser | Kind::Args) => {
            let (defs, values, named) = match shape {
                Shape::Named(f) => {
                    let (d, v) = named_fields(f, "__m")?;
                    (d, v, true)
                }
                Shape::Unit => (String::new(), Vec::new(), true),
                Shape::Tuple(_) => return Err("clap derives need named fields".into()),
            };
            let build = if matches!(shape, Shape::Unit) { name.clone() } else { construct(name, &values, named) };
            write!(
                out,
                "impl ::clap::Args for {name} {{ fn augment_args(cmd: ::clap::Command) -> ::clap::Command {{ {defs} cmd }} }}
                 impl ::clap::FromArgMatches for {name} {{ #[allow(unused_variables)] fn from_arg_matches(__m: &::clap::ArgMatches) -> ::core::result::Result<Self, ::clap::Error> {{ ::core::result::Result::Ok({build}) }} }}"
            )
            .unwrap();
            if kind == Kind::Parser {
                let default_name = "::core::env!(\"CARGO_PKG_NAME\")";
                let settings = if it.attrs.has("name") {
                    command_settings(&it.attrs, "")
                } else {
                    command_settings(&it.attrs, "").replacen(
                        "::clap::Command::new(\"\")",
                        &format!("::clap::Command::new({default_name})"),
                        1,
                    )
                };
                write!(out, "impl ::clap::CommandFactory for {name} {{ fn command() -> ::clap::Command {{ <Self as ::clap::Args>::augment_args({settings}) }} }} impl ::clap::Parser for {name} {{}}").unwrap();
            }
        }
        (Body::Enum(variants), Kind::Subcommand) => {
            let mut augment = String::from("let cmd = cmd");
            let mut names = Vec::new();
            let mut arms = String::new();
            for v in variants {
                let sub_name = v.attrs.get("name").and_then(string_literal).unwrap_or_else(|| kebab(&v.name));
                names.push(quote(&sub_name));
                let settings = command_settings(&v.attrs, &sub_name);
                let path = format!("{name}::{}", v.name);
                match &v.shape {
                    Shape::Unit => {
                        write!(augment, ".subcommand({settings})").unwrap();
                        write!(
                            arms,
                            "::core::option::Option::Some(({}, _)) => ::core::result::Result::Ok({path}),",
                            quote(&sub_name)
                        )
                        .unwrap();
                    }
                    Shape::Named(fields) => {
                        let (defs, values) = named_fields(fields, "__sm")?;
                        write!(augment, ".subcommand({{ let cmd = {settings}; {defs} cmd }})").unwrap();
                        write!(
                            arms,
                            "::core::option::Option::Some(({}, __sm)) => ::core::result::Result::Ok({}),",
                            quote(&sub_name),
                            construct(&path, &values, true)
                        )
                        .unwrap();
                    }
                    Shape::Tuple(fields) => {
                        let [only] = fields.as_slice() else {
                            return Err("a tuple subcommand variant needs exactly one field".into());
                        };
                        let ty = tokens_text(&only.ty);
                        if v.attrs.has("subcommand") {
                            write!(
                                augment,
                                ".subcommand(<{ty} as ::clap::Subcommand>::augment_subcommands({settings}))"
                            )
                            .unwrap();
                        } else {
                            write!(augment, ".subcommand(<{ty} as ::clap::Args>::augment_args({settings}))").unwrap();
                        }
                        write!(arms, "::core::option::Option::Some(({}, __sm)) => ::core::result::Result::Ok({path}(<{ty} as ::clap::FromArgMatches>::from_arg_matches(__sm)?)),", quote(&sub_name)).unwrap();
                    }
                }
            }
            augment.push(';');
            let has =
                if names.is_empty() { "false".to_string() } else { format!("matches!(name, {})", names.join(" | ")) };
            write!(
                out,
                "impl ::clap::Subcommand for {name} {{ fn augment_subcommands(cmd: ::clap::Command) -> ::clap::Command {{ {augment} cmd }} fn has_subcommand(name: &str) -> bool {{ {has} }} }}
                 impl ::clap::FromArgMatches for {name} {{ fn from_arg_matches(__m: &::clap::ArgMatches) -> ::core::result::Result<Self, ::clap::Error> {{ match __m.subcommand() {{ {arms} ::core::option::Option::Some((other, _)) => ::core::result::Result::Err(::clap::Error::raw(::clap::ErrorKind::InvalidSubcommand, ::std::format!(\"unrecognized subcommand '{{other}}'\"))), ::core::option::Option::None => ::core::result::Result::Err(::clap::Error::raw(::clap::ErrorKind::MissingSubcommand, \"a subcommand is required but one was not provided\")) }} }} }}"
            )
            .unwrap();
        }
        (Body::Enum(variants), Kind::ValueEnum) => {
            let mut list = Vec::new();
            let mut arms = String::new();
            for v in variants {
                if !matches!(v.shape, Shape::Unit) {
                    return Err("ValueEnum variants cannot have fields".into());
                }
                if v.attrs.flag("skip") {
                    continue;
                }
                let value_name = v.attrs.get("name").and_then(string_literal).unwrap_or_else(|| kebab(&v.name));
                list.push(format!("{name}::{}", v.name));
                let mut pv = format!("::clap::PossibleValue::new({})", quote(&value_name));
                let help = v.attrs.doc_text();
                if !help.is_empty() {
                    write!(pv, ".help({})", quote(&help)).unwrap();
                }
                if v.attrs.flag("hide") {
                    pv.push_str(".hide(true)");
                }
                if let Some(alias) = v.attrs.get("alias") {
                    write!(pv, ".alias({alias})").unwrap();
                }
                write!(arms, "{name}::{} => ::core::option::Option::Some({pv}),", v.name).unwrap();
            }
            write!(
                out,
                "impl ::clap::ValueEnum for {name} {{ fn value_variants<'a>() -> &'a [Self] {{ &[{}] }} fn to_possible_value(&self) -> ::core::option::Option<::clap::PossibleValue> {{ #[allow(unreachable_patterns)] match self {{ {arms} _ => ::core::option::Option::None }} }} }}",
                list.join(", ")
            )
            .unwrap();
        }
        (Body::Enum(_), _) => return Err("this derive needs a struct".into()),
        (Body::Struct(_), _) => return Err("this derive needs an enum".into()),
    }
    Ok(out)
}
