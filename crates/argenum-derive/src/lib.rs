//! The `ArgEnum` derive for fieldless enums: `Display` (variant name), `FromStr` (case-insensitive variant name or
//! `#[arg_enum(alias = "...")]`, `name = "..."` renames) and `variants() -> &'static [&'static str]`.
//! Current limit: no generics, no `#[arg_enum(case_insensitive)]` options, no cfg on variants; add them if a caller needs them.

use proc_macro::{Delimiter, TokenStream, TokenTree};

fn unquote(s: &str) -> String {
    s.trim_matches('"').to_string()
}

#[proc_macro_derive(ArgEnum, attributes(arg_enum))]
pub fn arg_enum(input: TokenStream) -> TokenStream {
    let tokens: Vec<TokenTree> = input.into_iter().collect();
    let mut i = 0;
    // Find `enum Name`.
    while i < tokens.len() {
        if matches!(&tokens[i], TokenTree::Ident(id) if id.to_string() == "enum") {
            break;
        }
        i += 1;
    }
    let name = match tokens.get(i + 1) {
        Some(TokenTree::Ident(id)) => id.to_string(),
        _ => return "compile_error!(\"ArgEnum needs an enum\");".parse().unwrap(),
    };
    let body = match tokens[i + 2..].iter().find_map(|t| match t {
        TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => Some(g.stream()),
        _ => None,
    }) {
        Some(b) => b,
        None => return "compile_error!(\"ArgEnum needs an enum body\");".parse().unwrap(),
    };

    // (variant, names it answers to)
    let mut variants: Vec<(String, Vec<String>)> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut rename: Option<String> = None;
    let mut cur: Option<String> = None;
    let mut it = body.into_iter().peekable();
    let flush = |cur: &mut Option<String>,
                 names: &mut Vec<String>,
                 rename: &mut Option<String>,
                 v: &mut Vec<(String, Vec<String>)>| {
        if let Some(c) = cur.take() {
            let mut all = vec![rename.take().unwrap_or_else(|| c.clone())];
            all.append(names);
            v.push((c, all));
        }
        names.clear();
        *rename = None;
    };
    while let Some(t) = it.next() {
        match t {
            TokenTree::Punct(p) if p.as_char() == '#' => {
                if let Some(TokenTree::Group(g)) = it.next() {
                    let inner: Vec<TokenTree> = g.stream().into_iter().collect();
                    if matches!(inner.first(), Some(TokenTree::Ident(id)) if id.to_string() == "arg_enum") {
                        if let Some(TokenTree::Group(args)) = inner.get(1) {
                            let a: Vec<TokenTree> = args.stream().into_iter().collect();
                            let mut k = 0;
                            while k + 2 < a.len() + 1 {
                                if let (Some(TokenTree::Ident(key)), Some(TokenTree::Literal(val))) =
                                    (a.get(k), a.get(k + 2))
                                {
                                    match key.to_string().as_str() {
                                        "alias" => names.push(unquote(&val.to_string())),
                                        "name" => rename = Some(unquote(&val.to_string())),
                                        // discriminant tokens
                                        _ => {}
                                    }
                                }
                                k += 4;
                            }
                        }
                    }
                }
            }
            TokenTree::Ident(id) if cur.is_none() => cur = Some(id.to_string()),
            TokenTree::Punct(p) if p.as_char() == ',' => flush(&mut cur, &mut names, &mut rename, &mut variants),
            _ => {}
        }
    }
    flush(&mut cur, &mut names, &mut rename, &mut variants);

    let mut out = String::new();
    out += &format!(
        "impl ::std::fmt::Display for {name} {{ fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {{ match self {{"
    );
    for (v, all) in &variants {
        out += &format!("{name}::{v} => f.write_str({:?}),", all[0]);
    }
    out += "}}}\n";
    out += &format!(
        "impl ::std::str::FromStr for {name} {{ type Err = ::std::string::String; fn from_str(s: &str) -> ::std::result::Result<Self, Self::Err> {{ let s = s.to_ascii_lowercase(); match s.as_str() {{"
    );
    for (v, all) in &variants {
        let pats: Vec<String> = all.iter().map(|n| format!("{:?}", n.to_ascii_lowercase())).collect();
        out += &format!("{} => Ok({name}::{v}),", pats.join(" | "));
    }
    out += &format!("_ => Err(format!(\"unknown {name} `{{s}}`\")) }} }} }}\n");
    let list: Vec<String> = variants.iter().map(|(_, all)| format!("{:?}", all[0])).collect();
    out += &format!(
        "impl {name} {{ /// Names the enum answers to when parsed.\n pub fn variants() -> &'static [&'static str] {{ &[{}] }} }}\n",
        list.join(",")
    );
    out.parse().unwrap()
}
