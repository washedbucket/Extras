//! `#[tokio::main]` and `#[tokio::test]` for Cascade's own tokio, written on the bare `proc_macro` API (no syn or
//! quote). Both turn `async fn` into a plain fn that builds a runtime and blocks on the body.

use proc_macro::{Delimiter, Group, Ident, Punct, Spacing, Span, TokenStream, TokenTree};

#[proc_macro_attribute]
pub fn main(args: TokenStream, item: TokenStream) -> TokenStream {
    expand(args, item, false)
}

#[proc_macro_attribute]
pub fn test(args: TokenStream, item: TokenStream) -> TokenStream {
    expand(args, item, true)
}

struct Options {
    multi: bool,
    workers: Option<String>,
    krate: String,
}

/// Reads `flavor = "..."`, `worker_threads = N` and `crate = "..."`; other keys (start_paused and the like) are
/// accepted and ignored.
fn options(args: TokenStream, test: bool) -> Result<Options, String> {
    let mut o = Options { multi: !test, workers: None, krate: "::tokio".into() };
    let tokens: Vec<TokenTree> = args.into_iter().collect();
    let mut i = 0;
    while i < tokens.len() {
        let key = match &tokens[i] {
            TokenTree::Ident(id) => id.to_string(),
            TokenTree::Punct(p) if p.as_char() == ',' => {
                i += 1;
                continue;
            }
            other => return Err(format!("unexpected `{other}` in the attribute")),
        };
        let value = match (tokens.get(i + 1), tokens.get(i + 2)) {
            (Some(TokenTree::Punct(p)), Some(v)) if p.as_char() == '=' => v.to_string(),
            _ => return Err(format!("`{key}` needs a value")),
        };
        let unquoted = value.trim_matches('"').to_string();
        match key.as_str() {
            "flavor" => match unquoted.as_str() {
                "multi_thread" => o.multi = true,
                "current_thread" => o.multi = false,
                other => return Err(format!("unknown flavor `{other}`")),
            },
            "worker_threads" => o.workers = Some(unquoted),
            "crate" => o.krate = format!("::{}", unquoted.trim_start_matches("::")),
            _ => {}
        }
        i += 3;
    }
    if o.workers.is_some() && !o.multi {
        return Err("worker_threads needs flavor = \"multi_thread\"".into());
    }
    Ok(o)
}

fn error(message: &str) -> TokenStream {
    format!("::core::compile_error!({message:?});").parse().expect("a compile_error call parses")
}

fn expand(args: TokenStream, item: TokenStream, test: bool) -> TokenStream {
    let o = match options(args, test) {
        Ok(o) => o,
        Err(e) => return error(&e),
    };
    let mut tokens: Vec<TokenTree> = item.into_iter().collect();
    // The body is the last brace group; `async` is dropped from the signature.
    let Some(body_at) =
        tokens.iter().rposition(|t| matches!(t, TokenTree::Group(g) if g.delimiter() == Delimiter::Brace))
    else {
        return error("expected a function with a body");
    };
    let Some(async_at) =
        tokens[..body_at].iter().position(|t| matches!(t, TokenTree::Ident(id) if id.to_string() == "async"))
    else {
        return error("the function must be `async fn`");
    };
    let TokenTree::Group(body) = tokens.remove(body_at) else { unreachable!() };
    tokens.remove(async_at);
    let builder = if o.multi { "new_multi_thread" } else { "new_current_thread" };
    let workers = o.workers.map(|n| format!(".worker_threads({n})")).unwrap_or_default();
    let runtime = format!(
        "{}::runtime::Builder::{builder}().enable_all(){workers}.build().expect(\"Failed building the Runtime\")",
        o.krate
    );
    let mut inner: TokenStream = "let body = async move".to_string().parse().expect("parses");
    inner.extend([TokenTree::Group(Group::new(Delimiter::Brace, body.stream()))]);
    let tail: TokenStream = format!("; {runtime}.block_on(body)").parse().expect("parses");
    inner.extend(tail);
    let mut out = TokenStream::new();
    if test {
        out.extend([
            TokenTree::Punct(Punct::new('#', Spacing::Alone)),
            TokenTree::Group(Group::new(
                Delimiter::Bracket,
                TokenStream::from(TokenTree::Ident(Ident::new("test", Span::call_site()))),
            )),
        ]);
    }
    out.extend(tokens);
    out.extend([TokenTree::Group(Group::new(Delimiter::Brace, inner))]);
    out
}
