//! `FromPrimitive` and `ToPrimitive` derives for enums whose variants carry no data. They read the item with plain
//! `proc_macro` tokens and generate impls of `num_traits::FromPrimitive` and `num_traits::ToPrimitive`, so the
//! using crate must depend on `num-traits`.

use proc_macro::{Delimiter, TokenStream, TokenTree};

fn enum_parts(input: TokenStream) -> (String, Vec<String>) {
    let mut it = input.into_iter();
    let mut name = String::new();
    while let Some(t) = it.next() {
        if let TokenTree::Ident(i) = &t {
            if i.to_string() == "enum" {
                if let Some(TokenTree::Ident(n)) = it.next() {
                    name = n.to_string();
                }
                break;
            }
        }
    }
    assert!(!name.is_empty(), "num-derive: only enums are supported");
    let mut variants = Vec::new();
    for t in it {
        if let TokenTree::Group(g) = t {
            if g.delimiter() == Delimiter::Brace {
                let mut expect = true;
                let mut toks = g.stream().into_iter();
                while let Some(t) = toks.next() {
                    match t {
                        TokenTree::Punct(p) if p.as_char() == '#' => {
                            toks.next();
                        }
                        TokenTree::Punct(p) if p.as_char() == ',' => expect = true,
                        TokenTree::Ident(i) if expect => {
                            variants.push(i.to_string());
                            expect = false;
                        }
                        _ => {}
                    }
                }
            }
            break;
        }
    }
    (name, variants)
}

#[proc_macro_derive(FromPrimitive)]
pub fn from_primitive(input: TokenStream) -> TokenStream {
    let (n, vs) = enum_parts(input);
    let mut i64s = String::new();
    let mut u64s = String::new();
    for v in &vs {
        i64s.push_str(&format!("if n == {n}::{v} as i64 {{ return Some({n}::{v}); }}\n"));
        u64s.push_str(&format!("if n as i128 == {n}::{v} as i128 {{ return Some({n}::{v}); }}\n"));
    }
    format!(
        "impl num_traits::FromPrimitive for {n} {{ \
         fn from_i64(n: i64) -> Option<Self> {{ {i64s} None }} \
         fn from_u64(n: u64) -> Option<Self> {{ {u64s} None }} }}"
    )
    .parse()
    .unwrap()
}

#[proc_macro_derive(ToPrimitive)]
pub fn to_primitive(input: TokenStream) -> TokenStream {
    let (n, _) = enum_parts(input);
    format!(
        "impl num_traits::ToPrimitive for {n} {{ \
         fn to_i64(&self) -> Option<i64> {{ Some(*self as i64) }} \
         fn to_u64(&self) -> Option<u64> {{ Some(*self as i64 as u64) }} }}"
    )
    .parse()
    .unwrap()
}
