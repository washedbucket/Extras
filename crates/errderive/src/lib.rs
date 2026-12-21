//! `#[derive(Error)]` for the cases the AV1 encoder uses: an enum or struct whose variants have an
//! `#[error("message")]` attribute, where the message can name fields (`{0}` for tuple fields, `{name}` for named
//! ones). It writes the `Display` impl from those messages and an empty `std::error::Error` impl. An item with no
//! `#[error]` attributes gets only the `Error` impl (the user writes `Display`).
//! Current limit: no #[from], #[source], #[backtrace] or `#[error(transparent)]`, and no extra format arguments after the string; add them when a new type needs them.

use proc_macro::{Delimiter, TokenStream, TokenTree};

/// One enum variant or the struct itself.
struct Shape {
    name: String,
    message: Option<String>,
    /// `Unit`, `Tuple(n)` or `Named(field names)`.
    fields: Fields,
}

enum Fields {
    Unit,
    Tuple(usize),
    Named(Vec<String>),
}

/// The string literal of an `#[error("...")]` attribute group, if this attribute is one.
fn error_message(attr: &proc_macro::Group) -> Option<String> {
    let mut it = attr.stream().into_iter();
    match it.next() {
        Some(TokenTree::Ident(i)) if i.to_string() == "error" => {}
        _ => return None,
    }
    if let Some(TokenTree::Group(args)) = it.next() {
        for t in args.stream() {
            if let TokenTree::Literal(l) = t {
                return Some(l.to_string());
            }
        }
    }
    None
}

fn parse_fields(g: &proc_macro::Group) -> Fields {
    match g.delimiter() {
        Delimiter::Parenthesis => {
            let (mut n, mut depth, mut any) = (0, 0i32, false);
            for t in g.stream() {
                match &t {
                    TokenTree::Punct(p) if p.as_char() == '<' => depth += 1,
                    TokenTree::Punct(p) if p.as_char() == '>' => depth -= 1,
                    TokenTree::Punct(p) if p.as_char() == ',' && depth == 0 => {
                        n += 1;
                        any = false;
                        continue;
                    }
                    _ => {}
                }
                any = true;
            }
            Fields::Tuple(n + usize::from(any))
        }
        _ => {
            let mut names = Vec::new();
            let mut depth = 0i32;
            let mut expect = true;
            let mut toks = g.stream().into_iter().peekable();
            while let Some(t) = toks.next() {
                match &t {
                    TokenTree::Punct(p) if p.as_char() == '#' => {
                        toks.next();
                    }
                    TokenTree::Punct(p) if p.as_char() == '<' => depth += 1,
                    TokenTree::Punct(p) if p.as_char() == '>' => depth -= 1,
                    TokenTree::Punct(p) if p.as_char() == ',' && depth == 0 => expect = true,
                    TokenTree::Ident(i) if expect && depth == 0 && i.to_string() != "pub" => {
                        names.push(i.to_string());
                        expect = false;
                    }
                    _ => {}
                }
            }
            Fields::Named(names)
        }
    }
}

/// Rewrites `{0}` to `{_0}` so tuple fields can be captured by name in the format string.
fn capture_names(lit: &str) -> String {
    let mut out = String::new();
    let b: Vec<char> = lit.chars().collect();
    let mut i = 0;
    while i < b.len() {
        out.push(b[i]);
        if b[i] == '{' {
            if i + 1 < b.len() && b[i + 1] == '{' {
                out.push('{');
                i += 2;
                continue;
            }
            if i + 1 < b.len() && b[i + 1].is_ascii_digit() {
                out.push('_');
            }
        }
        i += 1;
    }
    out
}

#[proc_macro_derive(Error, attributes(error, from, source, backtrace))]
pub fn derive_error(input: TokenStream) -> TokenStream {
    let mut it = input.into_iter().peekable();
    let mut item_message = None;
    let mut is_enum = false;
    let mut name = String::new();
    while let Some(t) = it.next() {
        match &t {
            TokenTree::Punct(p) if p.as_char() == '#' => {
                if let Some(TokenTree::Group(g)) = it.next() {
                    if let Some(m) = error_message(&g) {
                        item_message = Some(m);
                    }
                }
            }
            TokenTree::Ident(i) if i.to_string() == "enum" || i.to_string() == "struct" => {
                is_enum = i.to_string() == "enum";
                if let Some(TokenTree::Ident(n)) = it.next() {
                    name = n.to_string();
                }
                break;
            }
            _ => {}
        }
    }
    if let Some(TokenTree::Punct(p)) = it.peek() {
        if p.as_char() == '<' {
            panic!("thiserror: generics are not supported on {name}");
        }
    }
    let mut shapes: Vec<Shape> = Vec::new();
    if is_enum {
        let body = it.find_map(|t| match t {
            TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => Some(g),
            _ => None,
        });
        let mut toks = body.expect("thiserror: enum body").stream().into_iter().peekable();
        let mut message = None;
        while let Some(t) = toks.next() {
            match t {
                TokenTree::Punct(p) if p.as_char() == '#' => {
                    if let Some(TokenTree::Group(g)) = toks.next() {
                        if let Some(m) = error_message(&g) {
                            message = Some(m);
                        }
                    }
                }
                TokenTree::Ident(i) => {
                    let mut fields = Fields::Unit;
                    if let Some(TokenTree::Group(g)) = toks.peek() {
                        if g.delimiter() != Delimiter::None {
                            fields = parse_fields(g);
                            toks.next();
                        }
                    }
                    shapes.push(Shape { name: i.to_string(), message: message.take(), fields });
                    // skip an explicit discriminant and the trailing comma
                    for t in toks.by_ref() {
                        if matches!(&t, TokenTree::Punct(p) if p.as_char() == ',') {
                            break;
                        }
                    }
                }
                _ => {}
            }
        }
    } else {
        let mut fields = Fields::Unit;
        for t in it {
            if let TokenTree::Group(g) = t {
                fields = parse_fields(&g);
                break;
            }
        }
        shapes.push(Shape { name: String::new(), message: item_message, fields });
    }

    let mut out = String::new();
    if shapes.iter().any(|s| s.message.is_some()) {
        let mut arms = String::new();
        for s in &shapes {
            let path = if is_enum { format!("{name}::{}", s.name) } else { name.clone() };
            let pat = match &s.fields {
                Fields::Unit => path.clone(),
                Fields::Tuple(n) => {
                    format!("{path}({})", (0..*n).map(|i| format!("_{i}")).collect::<Vec<_>>().join(", "))
                }
                Fields::Named(f) => format!("{path} {{ {} }}", f.join(", ")),
            };
            let msg = s.message.as_deref().map(capture_names).unwrap_or_else(|| format!("\"{}\"", s.name));
            arms.push_str(&format!("{pat} => ::std::write!(f, {msg}),\n"));
        }
        out.push_str(&format!(
            "#[allow(unused_variables)] impl ::std::fmt::Display for {name} {{ fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {{ match self {{ {arms} }} }} }}\n"
        ));
    }
    out.push_str(&format!("impl ::std::error::Error for {name} {{}}\n"));
    out.parse().unwrap()
}
