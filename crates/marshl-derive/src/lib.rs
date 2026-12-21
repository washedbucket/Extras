//! Cascade's own `#[derive(Serialize, Deserialize)]`, written on the bare `proc_macro` API. Deserialize buffers the
//! input into `serde::__private::Content` and matches fields by name, which suits the self-describing formats the
//! workspace uses (JSON, TOML, YAML). Supported attributes: container `rename_all`, `tag`, `content`, `untagged`,
//! `default`, `deny_unknown_fields`, `transparent`, `from`, `try_from`, `into`, `rename`; field `rename`, `alias`,
//! `default`, `skip`, `skip_serializing`, `skip_deserializing`, `skip_serializing_if`, `flatten`; variant `rename`,
//! `alias`, `rename_all`, `skip`.

use proc_macro::{Delimiter, TokenStream, TokenTree};

#[proc_macro_derive(Serialize, attributes(serde))]
pub fn derive_serialize(input: TokenStream) -> TokenStream {
    run(input, true)
}

#[proc_macro_derive(Deserialize, attributes(serde))]
pub fn derive_deserialize(input: TokenStream) -> TokenStream {
    run(input, false)
}

fn run(input: TokenStream, ser: bool) -> TokenStream {
    let out = item(input).and_then(|it| if ser { serialize(&it) } else { deserialize(&it) });
    match out {
        Ok(code) => code.parse().unwrap_or_else(|e| error(&format!("serde_derive generated invalid code: {e:?}"))),
        Err(msg) => error(&msg),
    }
}

fn error(message: &str) -> TokenStream {
    format!("::core::compile_error!({message:?});").parse().expect("valid tokens")
}

#[derive(Default, Clone)]
struct Attrs {
    rename: Option<String>,
    rename_all: Option<String>,
    aliases: Vec<String>,
    /// `Some(None)` is `#[serde(default)]`, `Some(Some(path))` is `#[serde(default = "path")]`.
    default: Option<Option<String>>,
    skip_ser: bool,
    skip_de: bool,
    skip_if: Option<String>,
    deserialize_with: Option<String>,
    flatten: bool,
    tag: Option<String>,
    content: Option<String>,
    untagged: bool,
    deny: bool,
    transparent: bool,
    from: Option<String>,
    try_from: Option<String>,
    into: Option<String>,
}

struct Field {
    /// How the code names it: `x`, `r#type` or `0`.
    ident: String,
    /// The name before renaming, raw prefix removed.
    name: String,
    ty: String,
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
    /// Parameters with their bounds, defaults removed: `'a, T: Clone, const N: usize`.
    params: Vec<String>,
    /// Parameter names for the type: `'a, T, N`.
    args: Vec<String>,
    type_params: Vec<String>,
    lifetimes: Vec<String>,
    where_clause: String,
    attrs: Attrs,
    body: Body,
}

fn string_literal(lit: &str) -> Option<String> {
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
            Some(other) => out.push(other),
            None => {}
        }
    }
    Some(out)
}

/// Splits at top-level commas, treating `<` `>` as brackets (generic arguments contain commas).
fn split_commas(tokens: &[TokenTree]) -> Vec<Vec<TokenTree>> {
    let mut out = vec![Vec::new()];
    let mut angle = 0i32;
    let mut prev_dash = false;
    for t in tokens {
        if let TokenTree::Punct(p) = t {
            match p.as_char() {
                '<' => angle += 1,
                // `->` in a bound is not a closing bracket.
                '>' if angle > 0 && !prev_dash => angle -= 1,
                ',' if angle == 0 => {
                    out.push(Vec::new());
                    prev_dash = false;
                    continue;
                }
                _ => {}
            }
            prev_dash = p.as_char() == '-';
        } else {
            prev_dash = false;
        }
        out.last_mut().expect("a part exists").push(t.clone());
    }
    out.retain(|p| !p.is_empty());
    out
}

fn text(tokens: &[TokenTree]) -> String {
    tokens.iter().cloned().collect::<TokenStream>().to_string()
}

/// Reads one `#[...]` at `tokens[*i]`; returns false when there is none.
fn read_attr(tokens: &[TokenTree], i: &mut usize, attrs: &mut Attrs) -> Result<bool, String> {
    let (Some(TokenTree::Punct(p)), Some(TokenTree::Group(g))) = (tokens.get(*i), tokens.get(*i + 1)) else {
        return Ok(false);
    };
    if p.as_char() != '#' || g.delimiter() != Delimiter::Bracket {
        return Ok(false);
    }
    *i += 2;
    let inner: Vec<TokenTree> = g.stream().into_iter().collect();
    match (inner.first(), inner.get(1)) {
        (Some(TokenTree::Ident(name)), Some(TokenTree::Group(args))) if name.to_string() == "serde" => {
            let list: Vec<TokenTree> = args.stream().into_iter().collect();
            for part in split_commas(&list) {
                let Some(TokenTree::Ident(k)) = part.first() else { continue };
                let key = k.to_string();
                let value = match (part.get(1), part.get(2)) {
                    (Some(TokenTree::Punct(p)), Some(TokenTree::Literal(l))) if p.as_char() == '=' => {
                        Some(string_literal(&l.to_string()).ok_or("expected a string literal")?)
                    }
                    _ => None,
                };
                match (key.as_str(), value) {
                    ("rename", Some(v)) => attrs.rename = Some(v),
                    ("rename_all", Some(v)) => attrs.rename_all = Some(v),
                    ("alias", Some(v)) => attrs.aliases.push(v),
                    ("default", v) => attrs.default = Some(v),
                    ("skip", None) => {
                        attrs.skip_ser = true;
                        attrs.skip_de = true;
                    }
                    ("skip_serializing", None) => attrs.skip_ser = true,
                    ("skip_deserializing", None) => attrs.skip_de = true,
                    ("skip_serializing_if", Some(v)) => attrs.skip_if = Some(v),
                    ("deserialize_with", Some(v)) => attrs.deserialize_with = Some(v),
                    ("flatten", None) => attrs.flatten = true,
                    ("tag", Some(v)) => attrs.tag = Some(v),
                    ("content", Some(v)) => attrs.content = Some(v),
                    ("untagged", None) => attrs.untagged = true,
                    ("deny_unknown_fields", None) => attrs.deny = true,
                    ("transparent", None) => attrs.transparent = true,
                    ("from", Some(v)) => attrs.from = Some(v),
                    ("try_from", Some(v)) => attrs.try_from = Some(v),
                    ("into", Some(v)) => attrs.into = Some(v),
                    ("bound" | "crate" | "expecting" | "borrow", _) => {}
                    (other, _) => return Err(format!("serde_derive: unsupported attribute `{other}`")),
                }
            }
        }
        _ => {}
    }
    Ok(true)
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
        while read_attr(&part, &mut i, &mut attrs)? {}
        skip_vis(&part, &mut i);
        let (ident, name) = if named {
            let Some(TokenTree::Ident(id)) = part.get(i) else { return Err("expected a field name".into()) };
            i += 2;
            let ident = id.to_string();
            let name = ident.trim_start_matches("r#").to_string();
            (ident, name)
        } else {
            (n.to_string(), n.to_string())
        };
        out.push(Field { ident, name, ty: text(&part[i.min(part.len())..]), attrs });
    }
    Ok(out)
}

fn item(input: TokenStream) -> Result<Item, String> {
    let tokens: Vec<TokenTree> = input.into_iter().collect();
    let mut i = 0;
    let mut attrs = Attrs::default();
    while read_attr(&tokens, &mut i, &mut attrs)? {}
    skip_vis(&tokens, &mut i);
    let Some(TokenTree::Ident(kw)) = tokens.get(i) else { return Err("expected struct or enum".into()) };
    let kw = kw.to_string();
    let Some(TokenTree::Ident(name)) = tokens.get(i + 1) else { return Err("expected a type name".into()) };
    let name = name.to_string();
    i += 2;
    let (mut params, mut args, mut type_params, mut lifetimes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    if matches!(tokens.get(i), Some(TokenTree::Punct(p)) if p.as_char() == '<') {
        let start = i + 1;
        let mut depth = 0;
        let mut prev_dash = false;
        while let Some(t) = tokens.get(i) {
            if let TokenTree::Punct(p) = t {
                match p.as_char() {
                    '<' => depth += 1,
                    '>' if !prev_dash => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                prev_dash = p.as_char() == '-';
            }
            i += 1;
        }
        for part in split_commas(&tokens[start..i]) {
            // Drop `= default`.
            let cut =
                part.iter().position(|t| matches!(t, TokenTree::Punct(p) if p.as_char() == '=')).unwrap_or(part.len());
            let part = &part[..cut];
            match part.first() {
                Some(TokenTree::Punct(p)) if p.as_char() == '\'' => {
                    let lt = text(&part[..2]).replace(' ', "");
                    lifetimes.push(lt.clone());
                    args.push(lt);
                }
                Some(TokenTree::Ident(id)) if id.to_string() == "const" => args.push(text(&part[1..2])),
                Some(TokenTree::Ident(id)) => {
                    type_params.push(id.to_string());
                    args.push(id.to_string());
                }
                _ => return Err("unsupported generic parameter".into()),
            }
            params.push(text(part));
        }
        i += 1;
    }
    let body_at = tokens[i..]
        .iter()
        .position(|t| matches!(t, TokenTree::Group(g) if g.delimiter() != Delimiter::Bracket))
        .map(|p| p + i);
    let where_at =
        tokens[i..].iter().position(|t| matches!(t, TokenTree::Ident(id) if id.to_string() == "where")).map(|p| p + i);
    let where_clause = match where_at {
        Some(w) => {
            let end = match body_at {
                Some(b) if b > w => b,
                _ => tokens.len(),
            };
            let mut s = text(&tokens[w + 1..end]);
            s = s.trim_end_matches(';').trim().to_string();
            if !s.is_empty() && !s.ends_with(',') {
                s.push(',');
            }
            s
        }
        None => String::new(),
    };
    let group = body_at.and_then(|b| match &tokens[b] {
        TokenTree::Group(g) => Some(g.clone()),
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
                while read_attr(&part, &mut j, &mut vattrs)? {}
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
        _ => return Err("serde_derive: expected a struct or an enum".into()),
    };
    Ok(Item { name, params, args, type_params, lifetimes, where_clause, attrs, body })
}

/// ---- renaming ----
fn split_words(name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    for c in name.chars() {
        if c == '_' {
            if !cur.is_empty() {
                words.push(std::mem::take(&mut cur));
            }
        } else if c.is_uppercase() && !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
            cur.push(c);
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    words
}

fn capitalize(w: &str) -> String {
    let mut c = w.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
        None => String::new(),
    }
}

/// serde's RenameRule. A variant (PascalCase) or field (snake_case) name is split into words first.
fn rename(name: &str, rule: Option<&str>, is_variant: bool) -> Result<String, String> {
    let Some(rule) = rule else { return Ok(name.to_string()) };
    let words = split_words(name);
    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    Ok(match rule {
        "lowercase" => {
            if is_variant {
                name.to_lowercase()
            } else {
                name.to_string()
            }
        }
        "UPPERCASE" => name.to_uppercase(),
        "PascalCase" => words.iter().map(|w| capitalize(w)).collect(),
        "camelCase" => {
            let p: String = words.iter().map(|w| capitalize(w)).collect();
            let mut c = p.chars();
            c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
        "snake_case" => lower.join("_"),
        "SCREAMING_SNAKE_CASE" => lower.join("_").to_uppercase(),
        "kebab-case" => lower.join("-"),
        "SCREAMING-KEBAB-CASE" => lower.join("-").to_uppercase(),
        other => return Err(format!("serde_derive: unknown rename rule `{other}`")),
    })
}

fn field_key(f: &Field, rule: Option<&str>) -> Result<String, String> {
    match &f.attrs.rename {
        Some(r) => Ok(r.clone()),
        None => rename(&f.name, rule, false),
    }
}

fn variant_key(v: &Variant, rule: Option<&str>) -> Result<String, String> {
    match &v.attrs.rename {
        Some(r) => Ok(r.clone()),
        None => rename(&v.name, rule, true),
    }
}

fn lit(s: &str) -> String {
    format!("{s:?}")
}

fn impl_header(it: &Item, ser: bool) -> String {
    let mut params = it.params.clone();
    let mut wh = it.where_clause.clone();
    if ser {
        for t in &it.type_params {
            wh.push_str(&format!("{t}: ::serde::Serialize,"));
        }
    } else {
        params.insert(0, "'de".into());
        for t in &it.type_params {
            wh.push_str(&format!("{t}: ::serde::Deserialize<'de>,"));
        }
        for l in &it.lifetimes {
            wh.push_str(&format!("'de: {l},"));
        }
    }
    let args = if it.args.is_empty() { String::new() } else { format!("<{}>", it.args.join(", ")) };
    let trait_ = if ser { "::serde::Serialize".to_string() } else { "::serde::Deserialize<'de>".to_string() };
    format!("impl<{}> {trait_} for {}{args} where {wh}", params.join(", "), it.name)
}

/// ---- Serialize ----
enum StructMode<'a> {
    Plain,
    Variant(u32, &'a str),
    Tagged(&'a str, &'a str),
}

/// Serializes named fields; `access(field)` is an expression of type `&T`.
fn ser_named(
    type_name: &str,
    fields: &[Field],
    rule: Option<&str>,
    mode: StructMode<'_>,
    access: &dyn Fn(&Field) -> String,
) -> Result<String, String> {
    let shown: Vec<&Field> = fields.iter().filter(|f| !f.attrs.skip_ser).collect();
    let tname = lit(type_name);
    if shown.iter().any(|f| f.attrs.flatten) {
        if let StructMode::Variant(..) = mode {
            return Err("serde_derive: flatten inside an externally tagged struct variant is not supported".into());
        }
        let mut s =
            String::from("let mut __m = ::serde::Serializer::serialize_map(__s, ::core::option::Option::None)?;");
        if let StructMode::Tagged(tag, v) = mode {
            s += &format!("::serde::ser::SerializeMap::serialize_entry(&mut __m, {}, {})?;", lit(tag), lit(v));
        }
        for f in &shown {
            let a = access(f);
            let line = if f.attrs.flatten {
                format!("::serde::__private::flatten_into(&mut __m, {a})?;")
            } else {
                format!("::serde::ser::SerializeMap::serialize_entry(&mut __m, {}, {a})?;", lit(&field_key(f, rule)?))
            };
            s += &match &f.attrs.skip_if {
                Some(p) => format!("if !{p}({a}) {{ {line} }}"),
                None => line,
            };
        }
        s += "::serde::ser::SerializeMap::end(__m)";
        return Ok(s);
    }
    let mut len = format!("{}", shown.len() + matches!(mode, StructMode::Tagged(..)) as usize);
    for f in &shown {
        if let Some(p) = &f.attrs.skip_if {
            len += &format!(" - if {p}({}) {{ 1 }} else {{ 0 }}", access(f));
        }
    }
    let (open, tr) = match mode {
        StructMode::Plain | StructMode::Tagged(..) => {
            (format!("::serde::Serializer::serialize_struct(__s, {tname}, {len})?"), "SerializeStruct")
        }
        StructMode::Variant(idx, v) => (
            format!("::serde::Serializer::serialize_struct_variant(__s, {tname}, {idx}, {}, {len})?", lit(v)),
            "SerializeStructVariant",
        ),
    };
    let mut s = format!("let mut __st = {open};");
    if let StructMode::Tagged(tag, v) = mode {
        s += &format!("::serde::ser::{tr}::serialize_field(&mut __st, {}, {})?;", lit(tag), lit(v));
    }
    for f in &shown {
        let a = access(f);
        let key = lit(&field_key(f, rule)?);
        let line = format!("::serde::ser::{tr}::serialize_field(&mut __st, {key}, {a})?;");
        s += &match &f.attrs.skip_if {
            Some(p) => {
                format!("if !{p}({a}) {{ {line} }} else {{ ::serde::ser::{tr}::skip_field(&mut __st, {key})?; }}")
            }
            None => line,
        };
    }
    s += &format!("::serde::ser::{tr}::end(__st)");
    Ok(s)
}

/// Named fields as a `Content` map, for adjacently tagged struct variants.
fn content_map(fields: &[Field], rule: Option<&str>, access: &dyn Fn(&Field) -> String) -> Result<String, String> {
    let mut s = String::from("{ let mut __e = ::std::vec::Vec::new();");
    for f in fields.iter().filter(|f| !f.attrs.skip_ser) {
        let a = access(f);
        let push = format!(
            "__e.push((::serde::__private::Content::Str({}), ::serde::__private::to_content::<_, __S::Error>({a})?));",
            lit(&field_key(f, rule)?)
        );
        s += &match &f.attrs.skip_if {
            Some(p) => format!("if !{p}({a}) {{ {push} }}"),
            None => push,
        };
    }
    s += "::serde::__private::Content::Map(__e) }";
    Ok(s)
}

fn serialize(it: &Item) -> Result<String, String> {
    let a = &it.attrs;
    let name = &it.name;
    let body = if let Some(into) = &a.into {
        format!(
            "::serde::Serialize::serialize(&<{into} as ::core::convert::From<Self>>::from(::core::clone::Clone::clone(self)), __s)"
        )
    } else {
        match &it.body {
            Body::Struct(Shape::Unit) => format!("::serde::Serializer::serialize_unit_struct(__s, {})", lit(name)),
            Body::Struct(Shape::Named(fields)) if a.transparent => {
                let f = fields.iter().find(|f| !f.attrs.skip_ser).ok_or("transparent struct needs a field")?;
                format!("::serde::Serialize::serialize(&self.{}, __s)", f.ident)
            }
            Body::Struct(Shape::Tuple(fields)) if a.transparent || fields.len() == 1 => {
                if a.transparent {
                    "::serde::Serialize::serialize(&self.0, __s)".to_string()
                } else {
                    format!("::serde::Serializer::serialize_newtype_struct(__s, {}, &self.0)", lit(name))
                }
            }
            Body::Struct(Shape::Named(fields)) => {
                let key = a.rename.clone().unwrap_or_else(|| name.clone());
                ser_named(&key, fields, a.rename_all.as_deref(), StructMode::Plain, &|f| format!("&self.{}", f.ident))?
            }
            Body::Struct(Shape::Tuple(fields)) => {
                let shown: Vec<&Field> = fields.iter().filter(|f| !f.attrs.skip_ser).collect();
                let mut s = format!(
                    "let mut __t = ::serde::Serializer::serialize_tuple_struct(__s, {}, {})?;",
                    lit(name),
                    shown.len()
                );
                for f in shown {
                    s += &format!("::serde::ser::SerializeTupleStruct::serialize_field(&mut __t, &self.{})?;", f.ident);
                }
                s + "::serde::ser::SerializeTupleStruct::end(__t)"
            }
            Body::Enum(variants) => ser_enum(it, variants)?,
        }
    };
    Ok(format!(
        "const _: () = {{ #[automatically_derived] #[allow(unused_variables, unused_mut, unused_braces, dead_code, clippy::all)] {} {{ fn serialize<__S: ::serde::Serializer>(&self, __s: __S) -> ::core::result::Result<__S::Ok, __S::Error> {{ {body} }} }} }};",
        impl_header(it, true)
    ))
}

fn pattern(v: &Variant) -> String {
    match &v.shape {
        Shape::Unit => format!("Self::{}", v.name),
        Shape::Named(fs) => format!(
            "Self::{} {{ {} }}",
            v.name,
            fs.iter().enumerate().map(|(i, f)| format!("{}: __f{i}", f.ident)).collect::<Vec<_>>().join(", ")
        ),
        Shape::Tuple(fs) => {
            format!("Self::{}({})", v.name, (0..fs.len()).map(|i| format!("__f{i}")).collect::<Vec<_>>().join(", "))
        }
    }
}

fn binding(fields: &[Field]) -> impl Fn(&Field) -> String + '_ {
    move |f: &Field| {
        let i = fields.iter().position(|x| std::ptr::eq(x, f)).expect("field of this variant");
        format!("__f{i}")
    }
}

fn ser_enum(it: &Item, variants: &[Variant]) -> Result<String, String> {
    let a = &it.attrs;
    let ename = lit(&it.name);
    let rule = a.rename_all.as_deref();
    let mut arms = String::new();
    for (idx, v) in variants.iter().enumerate() {
        let idx = idx as u32;
        let key = variant_key(v, rule)?;
        let k = lit(&key);
        let vrule = v.attrs.rename_all.as_deref();
        let body = if v.attrs.skip_ser {
            format!(
                "::core::result::Result::Err(<__S::Error as ::serde::ser::Error>::custom(\"the enum variant {}::{} cannot be serialized\"))",
                it.name, v.name
            )
        } else if a.untagged {
            match &v.shape {
                Shape::Unit => "::serde::Serializer::serialize_unit(__s)".to_string(),
                Shape::Tuple(fs) if fs.len() == 1 => "::serde::Serialize::serialize(__f0, __s)".to_string(),
                Shape::Tuple(fs) => {
                    let mut s = format!("let mut __t = ::serde::Serializer::serialize_tuple(__s, {})?;", fs.len());
                    for i in 0..fs.len() {
                        s += &format!("::serde::ser::SerializeTuple::serialize_element(&mut __t, __f{i})?;");
                    }
                    s + "::serde::ser::SerializeTuple::end(__t)"
                }
                Shape::Named(fs) => ser_named(&v.name, fs, vrule, StructMode::Plain, &binding(fs))?,
            }
        } else if let (Some(tag), Some(content)) = (&a.tag, &a.content) {
            let (t, c) = (lit(tag), lit(content));
            match &v.shape {
                Shape::Unit => format!(
                    "let mut __st = ::serde::Serializer::serialize_struct(__s, {ename}, 1)?; ::serde::ser::SerializeStruct::serialize_field(&mut __st, {t}, {k})?; ::serde::ser::SerializeStruct::end(__st)"
                ),
                shape => {
                    let value = match shape {
                        Shape::Tuple(fs) if fs.len() == 1 => "__f0".to_string(),
                        Shape::Tuple(fs) => {
                            format!("&({},)", (0..fs.len()).map(|i| format!("__f{i}")).collect::<Vec<_>>().join(", "))
                        }
                        Shape::Named(fs) => format!("&{}", content_map(fs, vrule, &binding(fs))?),
                        Shape::Unit => unreachable!(),
                    };
                    format!(
                        "let mut __st = ::serde::Serializer::serialize_struct(__s, {ename}, 2)?; ::serde::ser::SerializeStruct::serialize_field(&mut __st, {t}, {k})?; ::serde::ser::SerializeStruct::serialize_field(&mut __st, {c}, {value})?; ::serde::ser::SerializeStruct::end(__st)"
                    )
                }
            }
        } else if let Some(tag) = &a.tag {
            let t = lit(tag);
            match &v.shape {
                Shape::Unit => format!(
                    "let mut __st = ::serde::Serializer::serialize_struct(__s, {ename}, 1)?; ::serde::ser::SerializeStruct::serialize_field(&mut __st, {t}, {k})?; ::serde::ser::SerializeStruct::end(__st)"
                ),
                Shape::Tuple(fs) if fs.len() == 1 => {
                    format!("::serde::__private::serialize_tagged(__s, {t}, {k}, __f0)")
                }
                Shape::Tuple(_) => {
                    return Err("serde_derive: internally tagged enums cannot hold tuple variants".into());
                }
                Shape::Named(fs) => ser_named(&it.name, fs, vrule, StructMode::Tagged(tag, &key), &binding(fs))?,
            }
        } else {
            match &v.shape {
                Shape::Unit => format!("::serde::Serializer::serialize_unit_variant(__s, {ename}, {idx}, {k})"),
                Shape::Tuple(fs) if fs.len() == 1 => {
                    format!("::serde::Serializer::serialize_newtype_variant(__s, {ename}, {idx}, {k}, __f0)")
                }
                Shape::Tuple(fs) => {
                    let mut s = format!(
                        "let mut __t = ::serde::Serializer::serialize_tuple_variant(__s, {ename}, {idx}, {k}, {})?;",
                        fs.len()
                    );
                    for i in 0..fs.len() {
                        s += &format!("::serde::ser::SerializeTupleVariant::serialize_field(&mut __t, __f{i})?;");
                    }
                    s + "::serde::ser::SerializeTupleVariant::end(__t)"
                }
                Shape::Named(fs) => ser_named(&it.name, fs, vrule, StructMode::Variant(idx, &key), &binding(fs))?,
            }
        };
        arms += &format!("{} => {{ {body} }}", pattern(v));
    }
    if variants.is_empty() {
        return Ok("match *self {}".into());
    }
    Ok(format!("#[allow(unused_variables)] match self {{ {arms} }}"))
}

/// ---- Deserialize ----
fn default_expr(f: &Field, container_default: bool) -> Option<String> {
    match &f.attrs.default {
        Some(Some(path)) => Some(format!("{path}()")),
        Some(None) => Some("::core::default::Default::default()".into()),
        None if container_default => Some(format!("__default.{}", f.ident)),
        None => None,
    }
}

/// Code that evaluates to `Result<CTOR, __D::Error>` from `entries` (a `Vec<(String, Content)>` expression).
fn de_named(
    ctor: &str,
    fields: &[Field],
    rule: Option<&str>,
    attrs: &Attrs,
    container_default: Option<&str>,
    entries: &str,
) -> Result<String, String> {
    let read: Vec<(usize, &Field)> =
        fields.iter().enumerate().filter(|(_, f)| !f.attrs.skip_de && !f.attrs.flatten).collect();
    let has_flatten = fields.iter().any(|f| f.attrs.flatten && !f.attrs.skip_de);
    let names: Vec<String> = read.iter().map(|(_, f)| field_key(f, rule)).collect::<Result<_, _>>()?;
    let mut s = format!(
        "{{ #[allow(dead_code)] const __FIELDS: &'static [&'static str] = &[{}]; let __entries: ::std::vec::Vec<(::std::string::String, ::serde::__private::Content<'de>)> = {entries};",
        names.iter().map(|n| lit(n)).collect::<Vec<_>>().join(", ")
    );
    for (i, f) in &read {
        s += &format!("let mut __v{i}: ::core::option::Option<{}> = ::core::option::Option::None;", f.ty);
    }
    s += "let mut __rest: ::std::vec::Vec<(::std::string::String, ::serde::__private::Content<'de>)> = ::std::vec::Vec::new();";
    s += "for (__k, __val) in __entries { match __k.as_str() {";
    for ((i, f), key) in read.iter().zip(&names) {
        let mut pats = vec![lit(key)];
        pats.extend(f.attrs.aliases.iter().map(|a| lit(a)));
        let read = match &f.attrs.deserialize_with {
            Some(path) => format!("{path}(::serde::__private::ContentDeserializer::<__D::Error>::new(__val))?"),
            None => format!("::serde::__private::from_content::<{}, __D::Error>(__val)?", f.ty),
        };
        s += &format!(
            "{} => {{ if __v{i}.is_some() {{ return ::core::result::Result::Err(<__D::Error as ::serde::de::Error>::duplicate_field({})); }} __v{i} = ::core::option::Option::Some({read}); }}",
            pats.join(" | "),
            lit(key)
        );
    }
    let fallback = if has_flatten {
        "__rest.push((__k, __val));".to_string()
    } else if attrs.deny {
        "return ::core::result::Result::Err(<__D::Error as ::serde::de::Error>::unknown_field(&__k, __FIELDS));"
            .to_string()
    } else {
        "let _ = __val;".to_string()
    };
    s += &format!("_ => {{ {fallback} }} }} }}");
    if let Some(d) = container_default {
        s += &format!("let __default: Self = {d};");
    }
    let mut inits = Vec::new();
    for (i, f) in fields.iter().enumerate() {
        let value = if f.attrs.skip_de {
            default_expr(f, container_default.is_some()).unwrap_or_else(|| "::core::default::Default::default()".into())
        } else if f.attrs.flatten {
            format!(
                "::serde::__private::from_content::<{}, __D::Error>(::serde::__private::entries_content(::core::clone::Clone::clone(&__rest)))?",
                f.ty
            )
        } else {
            let key = field_key(f, rule)?;
            let missing = default_expr(f, container_default.is_some()).unwrap_or_else(|| {
                format!("::serde::__private::missing_field::<{}, __D::Error>({})?", f.ty, lit(&key))
            });
            format!(
                "match __v{i} {{ ::core::option::Option::Some(__x) => __x, ::core::option::Option::None => {missing} }}"
            )
        };
        inits.push(format!("{}: {value}", f.ident));
    }
    s += &format!("let _ = &__rest; ::core::result::Result::Ok({ctor} {{ {} }}) }}", inits.join(", "));
    Ok(s)
}

fn de_tuple(ctor: &str, fields: &[Field], content: &str) -> String {
    let mut s = format!(
        "{{ let mut __it = ::serde::__private::seq_items::<__D::Error>({content}, {})?; ::core::result::Result::Ok({ctor}(",
        fields.len()
    );
    for f in fields {
        s += &format!(
            "::serde::__private::from_content::<{}, __D::Error>(::serde::__private::next_item::<__D::Error>(&mut __it)?)?,",
            f.ty
        );
    }
    s + ")) }"
}

fn container_default(a: &Attrs) -> Option<String> {
    match &a.default {
        Some(Some(p)) => Some(format!("{p}()")),
        Some(None) => Some("::core::default::Default::default()".into()),
        None => None,
    }
}

fn deserialize(it: &Item) -> Result<String, String> {
    let a = &it.attrs;
    let content = "let __c = <::serde::__private::Content<'de> as ::serde::Deserialize<'de>>::deserialize(__d)?;";
    let body = if let Some(from) = &a.from {
        format!(
            "<{from} as ::serde::Deserialize<'de>>::deserialize(__d).map(<Self as ::core::convert::From<{from}>>::from)"
        )
    } else if let Some(from) = &a.try_from {
        format!(
            "let __v = <{from} as ::serde::Deserialize<'de>>::deserialize(__d)?; <Self as ::core::convert::TryFrom<{from}>>::try_from(__v).map_err(<__D::Error as ::serde::de::Error>::custom)"
        )
    } else {
        match &it.body {
            Body::Struct(Shape::Unit) => format!("{content} let _ = __c; ::core::result::Result::Ok(Self)"),
            Body::Struct(Shape::Named(fields)) if a.transparent => {
                let f = fields.iter().find(|f| !f.attrs.skip_de).ok_or("transparent struct needs a field")?;
                let inits: Vec<String> = fields
                    .iter()
                    .map(|x| {
                        if std::ptr::eq(x, f) {
                            format!("{}: <{} as ::serde::Deserialize<'de>>::deserialize(__d)?", x.ident, x.ty)
                        } else {
                            format!(
                                "{}: {}",
                                x.ident,
                                default_expr(x, false).unwrap_or_else(|| "::core::default::Default::default()".into())
                            )
                        }
                    })
                    .collect();
                format!("::core::result::Result::Ok(Self {{ {} }})", inits.join(", "))
            }
            Body::Struct(Shape::Tuple(fields)) if fields.len() == 1 => {
                format!(
                    "::core::result::Result::Ok(Self(<{} as ::serde::Deserialize<'de>>::deserialize(__d)?))",
                    fields[0].ty
                )
            }
            Body::Struct(Shape::Named(fields)) => {
                let d = container_default(a);
                format!(
                    "{content} {}",
                    de_named(
                        "Self",
                        fields,
                        a.rename_all.as_deref(),
                        a,
                        d.as_deref(),
                        "::serde::__private::struct_entries::<__D::Error>(__c, __FIELDS)?"
                    )?
                )
            }
            Body::Struct(Shape::Tuple(fields)) => format!("{content} {}", de_tuple("Self", fields, "__c")),
            Body::Enum(variants) => format!("{content} {}", de_enum(it, variants)?),
        }
    };
    Ok(format!(
        "const _: () = {{ #[automatically_derived] #[allow(unused_variables, unused_mut, unused_braces, dead_code, clippy::all)] {} {{ fn deserialize<__D: ::serde::Deserializer<'de>>(__d: __D) -> ::core::result::Result<Self, __D::Error> {{ {body} }} }} }};",
        impl_header(it, false)
    ))
}

/// The value of one variant, given `val` (an `Option<Content>` expression, consumed).
fn de_variant_value(it: &Item, v: &Variant, val: &str) -> Result<String, String> {
    let ctor = format!("Self::{}", v.name);
    let need = format!("::serde::__private::need_value::<__D::Error>({val})?");
    let vrule = v.attrs.rename_all.as_deref();
    Ok(match &v.shape {
        Shape::Unit => format!("{{ let _ = {val}; ::core::result::Result::Ok({ctor}) }}"),
        Shape::Tuple(fs) if fs.len() == 1 => format!(
            "::core::result::Result::Ok({ctor}(::serde::__private::from_content::<{}, __D::Error>({need})?))",
            fs[0].ty
        ),
        Shape::Tuple(fs) => de_tuple(&ctor, fs, &need),
        Shape::Named(fs) => de_named(
            &ctor,
            fs,
            vrule,
            &it.attrs,
            None,
            &format!("::serde::__private::struct_entries::<__D::Error>({need}, __FIELDS)?"),
        )?,
    })
}

fn de_enum(it: &Item, variants: &[Variant]) -> Result<String, String> {
    let a = &it.attrs;
    let rule = a.rename_all.as_deref();
    let live: Vec<&Variant> = variants.iter().filter(|v| !v.attrs.skip_de).collect();
    let mut keys = Vec::new();
    for v in &live {
        keys.push(variant_key(v, rule)?);
    }
    let variants_const = format!(
        "#[allow(dead_code)] const __VARIANTS: &'static [&'static str] = &[{}];",
        keys.iter().map(|k| lit(k)).collect::<Vec<_>>().join(", ")
    );
    if a.untagged {
        let mut s = String::new();
        for v in &live {
            let ctor = format!("Self::{}", v.name);
            let attempt = match &v.shape {
                Shape::Unit => format!(
                    "if ::core::matches!(__c, ::serde::__private::Content::Unit | ::serde::__private::Content::None) {{ return ::core::result::Result::Ok({ctor}); }}"
                ),
                shape => {
                    let inner = match shape {
                        Shape::Tuple(fs) if fs.len() == 1 => format!(
                            "::core::result::Result::Ok({ctor}(::serde::__private::from_content::<{}, __D::Error>(::core::clone::Clone::clone(&__c))?))",
                            fs[0].ty
                        ),
                        Shape::Tuple(fs) => de_tuple(&ctor, fs, "::core::clone::Clone::clone(&__c)"),
                        Shape::Named(fs) => de_named(
                            &ctor,
                            fs,
                            v.attrs.rename_all.as_deref(),
                            a,
                            None,
                            "::serde::__private::struct_entries::<__D::Error>(::core::clone::Clone::clone(&__c), __FIELDS)?",
                        )?,
                        Shape::Unit => unreachable!(),
                    };
                    format!(
                        "if let ::core::result::Result::Ok(__x) = (|| -> ::core::result::Result<Self, __D::Error> {{ {inner} }})() {{ return ::core::result::Result::Ok(__x); }}"
                    )
                }
            };
            s += &attempt;
        }
        return Ok(format!(
            "{s} ::core::result::Result::Err(<__D::Error as ::serde::de::Error>::custom(\"data did not match any variant of untagged enum {}\"))",
            it.name
        ));
    }
    let (prelude, val) = if let Some(tag) = &a.tag {
        let take_tag = format!(
            "let mut __entries = ::serde::__private::struct_entries::<__D::Error>(__c, &[])?; let __tag: ::std::string::String = match ::serde::__private::take_entry(&mut __entries, {t}) {{ ::core::option::Option::Some(__t) => __t.as_key().ok_or_else(|| <__D::Error as ::serde::de::Error>::custom(\"invalid enum tag\"))?, ::core::option::Option::None => return ::core::result::Result::Err(<__D::Error as ::serde::de::Error>::missing_field({t})) }};",
            t = lit(tag)
        );
        match &a.content {
            Some(c) => {
                (format!("{take_tag} let __val = ::serde::__private::take_entry(&mut __entries, {});", lit(c)), "__val")
            }
            None => (take_tag, "INTERNAL"),
        }
    } else {
        ("let (__tag, __val) = ::serde::__private::enum_parts::<__D::Error>(__c)?;".to_string(), "__val")
    };
    let mut arms = String::new();
    for (v, key) in live.iter().zip(&keys) {
        let mut pats = vec![lit(key)];
        pats.extend(v.attrs.aliases.iter().map(|x| lit(x)));
        let value = if val == "INTERNAL" {
            let ctor = format!("Self::{}", v.name);
            match &v.shape {
                Shape::Unit => format!("{{ let _ = __entries; ::core::result::Result::Ok({ctor}) }}"),
                Shape::Tuple(fs) if fs.len() == 1 => format!(
                    "::core::result::Result::Ok({ctor}(::serde::__private::from_content::<{}, __D::Error>(::serde::__private::entries_content(__entries))?))",
                    fs[0].ty
                ),
                Shape::Tuple(_) => {
                    return Err("serde_derive: internally tagged enums cannot hold tuple variants".into());
                }
                Shape::Named(fs) => de_named(&ctor, fs, v.attrs.rename_all.as_deref(), a, None, "__entries")?,
            }
        } else {
            de_variant_value(it, v, val)?
        };
        arms += &format!("{} => {value},", pats.join(" | "));
    }
    Ok(format!(
        "{variants_const} {prelude} match __tag.as_str() {{ {arms} _ => ::core::result::Result::Err(<__D::Error as ::serde::de::Error>::unknown_variant(&__tag, __VARIANTS)) }}"
    ))
}
