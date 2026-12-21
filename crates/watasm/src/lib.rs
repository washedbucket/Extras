//! Cascade's own `wat`: assembles the WebAssembly text format into a binary module. It covers the MVP plus sign
//! extension, saturating truncation, bulk memory, reference types and tail calls, in both the flat and the folded
//! (s-expression) instruction forms, with `$names` for every index space and inline imports and exports.

mod lex;
mod num;
mod ops;

use lex::{Pos, Sx};
use ops::Imm;
use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

/// Why assembling failed, with the line and column where known.
#[derive(Debug, Clone)]
pub struct Error {
    pos: Option<Pos>,
    msg: String,
    file: Option<PathBuf>,
}

impl Error {
    pub(crate) fn at(pos: Pos, msg: impl Into<String>) -> Error {
        Error { pos: Some(pos), msg: msg.into(), file: None }
    }

    fn plain(msg: impl Into<String>) -> Error {
        Error { pos: None, msg: msg.into(), file: None }
    }

    pub fn set_path<P: AsRef<Path>>(&mut self, path: P) {
        self.file = Some(path.as_ref().to_path_buf());
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(file) = &self.file {
            write!(f, "{}:", file.display())?;
        }
        if let Some(p) = self.pos {
            write!(f, "{}:{}: ", p.line, p.col)?;
        }
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Error {}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Assembles WebAssembly text into a binary module.
pub fn parse_str(wat: impl AsRef<str>) -> Result<Vec<u8>> {
    let tree = lex::parse(wat.as_ref())?;
    assemble(&tree)
}

/// A binary module passes through unchanged; anything else is read as UTF-8 text and assembled.
pub fn parse_bytes(bytes: &[u8]) -> Result<Cow<'_, [u8]>> {
    if bytes.starts_with(b"\0asm") {
        return Ok(Cow::Borrowed(bytes));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::plain("input is neither a wasm binary nor UTF-8 text"))?;
    parse_str(text).map(Cow::Owned)
}

pub fn parse_file(path: impl AsRef<Path>) -> Result<Vec<u8>> {
    let path = path.as_ref();
    let bytes = std::fs::read(path).map_err(|e| {
        let mut err = Error::plain(format!("failed to read: {e}"));
        err.set_path(path);
        err
    })?;
    parse_bytes(&bytes).map(Cow::into_owned).map_err(|mut e| {
        e.set_path(path);
        e
    })
}

fn assemble(tree: &[Sx]) -> Result<Vec<u8>> {
    let fields: Vec<&Sx> = match tree {
        [one] if one.head() == Some("module") => {
            let items = one.list().expect("list");
            let mut rest = &items[1..];
            if rest.first().and_then(Sx::atom).is_some_and(|a| a.starts_with('$')) {
                rest = &rest[1..];
            }
            match rest.first().and_then(Sx::atom) {
                Some("binary") => return strings(&rest[1..]),
                Some("quote") => {
                    let text = String::from_utf8(strings(&rest[1..])?)
                        .map_err(|_| Error::at(one.pos(), "quoted module is not UTF-8"))?;
                    return parse_str(text);
                }
                _ => {}
            }
            rest.iter().collect()
        }
        // A file may hold the module's fields without the `(module ...)` around them.
        _ => tree.iter().collect(),
    };
    let mut m = Module::default();
    m.build(&fields)?;
    m.encode()
}

fn strings(items: &[Sx]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for s in items {
        match s {
            Sx::Str(b, _) => out.extend_from_slice(b),
            other => return Err(Error::at(other.pos(), "expected a string")),
        }
    }
    Ok(out)
}

fn uleb(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

fn sleb(out: &mut Vec<u8>, mut v: i64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        let done = (v == 0 && b & 0x40 == 0) || (v == -1 && b & 0x40 != 0);
        out.push(if done { b } else { b | 0x80 });
        if done {
            return;
        }
    }
}

fn name(out: &mut Vec<u8>, s: &[u8]) {
    uleb(out, s.len() as u64);
    out.extend_from_slice(s);
}

fn is_idx(a: &str) -> bool {
    a.starts_with('$') || a.as_bytes().first().is_some_and(u8::is_ascii_digit)
}

fn valtype(s: &Sx) -> Result<u8> {
    Ok(match s.atom() {
        Some("i32") => 0x7f,
        Some("i64") => 0x7e,
        Some("f32") => 0x7d,
        Some("f64") => 0x7c,
        Some("v128") => 0x7b,
        Some("funcref") => 0x70,
        Some("externref") => 0x6f,
        _ => return Err(Error::at(s.pos(), "expected a value type")),
    })
}

/// A name-to-index map for one index space.
#[derive(Default)]
struct Space {
    names: HashMap<String, u32>,
    count: u32,
}

impl Space {
    fn define(&mut self, id: Option<&str>, pos: Pos) -> Result<u32> {
        let idx = self.count;
        if let Some(id) = id
            && self.names.insert(id.to_string(), idx).is_some()
        {
            return Err(Error::at(pos, format!("duplicate name {id}")));
        }
        self.count += 1;
        Ok(idx)
    }

    fn resolve(&self, s: &Sx, what: &str) -> Result<u32> {
        let a = s.atom().ok_or_else(|| Error::at(s.pos(), format!("expected a {what} index")))?;
        if a.starts_with('$') {
            self.names.get(a).copied().ok_or_else(|| Error::at(s.pos(), format!("unknown {what} {a}")))
        } else {
            num::u32(a).ok_or_else(|| Error::at(s.pos(), format!("bad {what} index {a}")))
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct FuncType {
    params: Vec<u8>,
    results: Vec<u8>,
}

/// Name, inline exports and inline import at the head of a field.
struct Head<'a> {
    id: Option<&'a str>,
    exports: Vec<Vec<u8>>,
    import: Option<(Vec<u8>, Vec<u8>)>,
    rest: &'a [Sx],
}

fn head(items: &[Sx]) -> Result<Head<'_>> {
    let mut i = 0;
    let id = items.first().and_then(Sx::atom).filter(|a| a.starts_with('$'));
    if id.is_some() {
        i += 1;
    }
    let mut exports = Vec::new();
    let mut import = None;
    while let Some(item) = items.get(i) {
        match item.head() {
            Some("export") => {
                let l = item.list().expect("list");
                exports.push(strings(&l[1..2.min(l.len())])?);
            }
            Some("import") => {
                let l = item.list().expect("list");
                if l.len() != 3 {
                    return Err(Error::at(item.pos(), "expected (import \"module\" \"name\")"));
                }
                import = Some((strings(&l[1..2])?, strings(&l[2..3])?));
            }
            _ => break,
        }
        i += 1;
    }
    Ok(Head { id, exports, import, rest: &items[i..] })
}

struct FuncDef<'a> {
    ty: u32,
    param_names: Vec<Option<String>>,
    body: &'a [Sx],
}

struct GlobalDef<'a> {
    ty: [u8; 2],
    init: &'a [Sx],
    pos: Pos,
}

#[derive(Default)]
struct Module<'a> {
    types: Vec<FuncType>,
    type_names: Space,
    funcs: Space,
    tables: Space,
    mems: Space,
    globals: Space,
    elems: Space,
    datas: Space,
    imports: Vec<Vec<u8>>,
    func_defs: Vec<FuncDef<'a>>,
    table_defs: Vec<Vec<u8>>,
    mem_defs: Vec<Vec<u8>>,
    global_defs: Vec<GlobalDef<'a>>,
    exports: Vec<(Vec<u8>, u8, u32)>,
    start: Option<u32>,
    elem_segs: Vec<Vec<u8>>,
    data_segs: Vec<Vec<u8>>,
    uses_data_count: bool,
    /// Index-space users that need every name first: the encoded later in `build`.
    deferred: Vec<&'a Sx>,
    /// Inline `(table funcref (elem ...))` and `(memory (data ...))` segments, encoded after names are known.
    inline_elems: Vec<(u32, &'a [Sx])>,
    inline_datas: Vec<(u32, &'a [Sx])>,
}

impl<'a> Module<'a> {
    fn type_index(&mut self, ft: FuncType) -> u32 {
        if let Some(i) = self.types.iter().position(|t| *t == ft) {
            return i as u32;
        }
        self.types.push(ft);
        self.type_names.count += 1;
        self.types.len() as u32 - 1
    }

    /// `(type x)? (param ...)* (result ...)*` starting at `items[*i]`.
    fn typeuse(&mut self, items: &[Sx], i: &mut usize) -> Result<(u32, Vec<Option<String>>)> {
        let mut explicit = None;
        if let Some(item) = items.get(*i).filter(|s| s.head() == Some("type")) {
            let l = item.list().expect("list");
            let t = l.get(1).ok_or_else(|| Error::at(item.pos(), "expected a type index"))?;
            explicit = Some((self.type_names.resolve(t, "type")?, item.pos()));
            *i += 1;
        }
        let mut ft = FuncType { params: Vec::new(), results: Vec::new() };
        let mut names = Vec::new();
        let mut any = false;
        while let Some(item) = items.get(*i) {
            match item.head() {
                Some("param") => {
                    let l = &item.list().expect("list")[1..];
                    if let Some(id) = l.first().and_then(Sx::atom).filter(|a| a.starts_with('$')) {
                        let t = l.get(1).ok_or_else(|| Error::at(item.pos(), "expected a parameter type"))?;
                        ft.params.push(valtype(t)?);
                        names.push(Some(id.to_string()));
                    } else {
                        for t in l {
                            ft.params.push(valtype(t)?);
                            names.push(None);
                        }
                    }
                }
                Some("result") => {
                    for t in &item.list().expect("list")[1..] {
                        ft.results.push(valtype(t)?);
                    }
                }
                _ => break,
            }
            any = true;
            *i += 1;
        }
        match explicit {
            Some((idx, pos)) => {
                let t = self.types.get(idx as usize).ok_or_else(|| Error::at(pos, "type index out of range"))?;
                if any && *t != ft {
                    return Err(Error::at(pos, "inline signature does not match the type"));
                }
                if !any {
                    names = vec![None; t.params.len()];
                }
                Ok((idx, names))
            }
            None => Ok((self.type_index(ft), names)),
        }
    }

    fn limits(items: &[Sx], pos: Pos) -> Result<(Vec<u8>, usize)> {
        let mut out = Vec::new();
        let min =
            items.first().and_then(Sx::atom).and_then(num::u64).ok_or_else(|| Error::at(pos, "expected limits"))?;
        let max = items.get(1).and_then(Sx::atom).and_then(num::u64);
        let shared = items.get(if max.is_some() { 2 } else { 1 }).and_then(Sx::atom) == Some("shared");
        out.push(max.is_some() as u8 | if shared { 2 } else { 0 });
        uleb(&mut out, min);
        if let Some(max) = max {
            uleb(&mut out, max);
        }
        Ok((out, 1 + max.is_some() as usize + shared as usize))
    }

    fn globaltype(s: &Sx) -> Result<[u8; 2]> {
        if s.head() == Some("mut") {
            let l = s.list().expect("list");
            let t = l.get(1).ok_or_else(|| Error::at(s.pos(), "expected a type"))?;
            return Ok([valtype(t)?, 1]);
        }
        Ok([valtype(s)?, 0])
    }

    fn reftype(s: Option<&Sx>, pos: Pos) -> Result<u8> {
        match s.and_then(Sx::atom) {
            Some("funcref") | Some("anyfunc") => Ok(0x70),
            Some("externref") => Ok(0x6f),
            _ => Err(Error::at(pos, "expected funcref or externref")),
        }
    }

    fn build(&mut self, fields: &[&'a Sx]) -> Result<()> {
        // Explicit types first: they own the low indices.
        for f in fields {
            if f.head() == Some("type") {
                let l = f.list().expect("list");
                let mut i = 1;
                let id = l.get(1).and_then(Sx::atom).filter(|a| a.starts_with('$'));
                if id.is_some() {
                    i += 1;
                }
                let func = l
                    .get(i)
                    .filter(|s| s.head() == Some("func"))
                    .ok_or_else(|| Error::at(f.pos(), "expected (func ...)"))?;
                let fl = func.list().expect("list");
                let mut j = 1;
                let mut ft = FuncType { params: Vec::new(), results: Vec::new() };
                while let Some(item) = fl.get(j) {
                    let items = &item.list().ok_or_else(|| Error::at(item.pos(), "expected (param) or (result)"))?[1..];
                    match item.head() {
                        Some("param") => {
                            let skip = items.first().and_then(Sx::atom).is_some_and(|a| a.starts_with('$')) as usize;
                            for t in &items[skip..] {
                                ft.params.push(valtype(t)?);
                            }
                        }
                        Some("result") => {
                            for t in items {
                                ft.results.push(valtype(t)?);
                            }
                        }
                        _ => return Err(Error::at(item.pos(), "expected (param) or (result)")),
                    }
                    j += 1;
                }
                self.type_names.define(id, f.pos())?;
                self.types.push(ft);
            }
        }
        // Imports take the low indices of their space, wherever they appear.
        for pass in [true, false] {
            for f in fields {
                let l = f.list().ok_or_else(|| Error::at(f.pos(), "expected a module field"))?;
                let kw = l.first().and_then(Sx::atom).unwrap_or("");
                if kw == "import" {
                    if pass {
                        self.import(f)?;
                    }
                    continue;
                }
                if !matches!(kw, "func" | "table" | "memory" | "global") {
                    continue;
                }
                let h = head(&l[1..])?;
                if h.import.is_some() == pass {
                    self.item(kw, h, f.pos())?;
                }
            }
        }
        for f in fields {
            let l = f.list().expect("list");
            match l.first().and_then(Sx::atom).unwrap_or("") {
                "type" | "import" | "func" | "table" | "memory" | "global" => {}
                "elem" => {
                    let id = l.get(1).and_then(Sx::atom).filter(|a| a.starts_with('$'));
                    self.elems.define(id, f.pos())?;
                    self.deferred.push(f);
                }
                "data" => {
                    let id = l.get(1).and_then(Sx::atom).filter(|a| a.starts_with('$'));
                    self.datas.define(id, f.pos())?;
                    self.deferred.push(f);
                }
                "export" | "start" => self.deferred.push(f),
                other => return Err(Error::at(f.pos(), format!("unknown module field {other}"))),
            }
        }
        // Inline segments come after the explicit ones in the index spaces.
        for _ in 0..self.inline_elems.len() {
            self.elems.define(None, Pos::default())?;
        }
        for _ in 0..self.inline_datas.len() {
            self.datas.define(None, Pos::default())?;
        }
        for f in std::mem::take(&mut self.deferred) {
            let l = f.list().expect("list");
            match l[0].atom().expect("keyword") {
                "elem" => self.elem(f)?,
                "data" => self.data(f)?,
                "start" => {
                    let target = l.get(1).ok_or_else(|| Error::at(f.pos(), "expected a function"))?;
                    self.start = Some(self.funcs.resolve(target, "function")?);
                }
                _ => {
                    let n = strings(&l[1..2.min(l.len())])?;
                    let desc = l
                        .get(2)
                        .and_then(Sx::list)
                        .ok_or_else(|| Error::at(f.pos(), "expected an export description"))?;
                    let target = desc.get(1).ok_or_else(|| Error::at(f.pos(), "expected an index"))?;
                    let (kind, idx) = match desc[0].atom() {
                        Some("func") => (0, self.funcs.resolve(target, "function")?),
                        Some("table") => (1, self.tables.resolve(target, "table")?),
                        Some("memory") => (2, self.mems.resolve(target, "memory")?),
                        Some("global") => (3, self.globals.resolve(target, "global")?),
                        _ => return Err(Error::at(f.pos(), "expected func, table, memory or global")),
                    };
                    self.exports.push((n, kind, idx));
                }
            }
        }
        for (table, items) in std::mem::take(&mut self.inline_elems) {
            let mut seg = Vec::new();
            if table == 0 {
                seg.push(0);
            } else {
                seg.push(2);
                uleb(&mut seg, table as u64);
            }
            seg.extend_from_slice(&[0x41, 0, 0x0b]);
            if table != 0 {
                seg.push(0);
            }
            uleb(&mut seg, items.len() as u64);
            for it in items {
                uleb(&mut seg, self.funcs.resolve(it, "function")? as u64);
            }
            self.elem_segs.push(seg);
        }
        for (mem, items) in std::mem::take(&mut self.inline_datas) {
            let mut seg = Vec::new();
            if mem == 0 {
                seg.push(0);
            } else {
                seg.push(2);
                uleb(&mut seg, mem as u64);
            }
            seg.extend_from_slice(&[0x41, 0, 0x0b]);
            name(&mut seg, &strings(items)?);
            self.data_segs.push(seg);
        }
        Ok(())
    }

    fn import(&mut self, f: &'a Sx) -> Result<()> {
        let l = f.list().expect("list");
        if l.len() != 4 {
            return Err(Error::at(f.pos(), "expected (import \"module\" \"name\" (desc))"));
        }
        let (module, field) = (strings(&l[1..2])?, strings(&l[2..3])?);
        let desc = l[3].list().ok_or_else(|| Error::at(l[3].pos(), "expected an import description"))?;
        let kw = desc.first().and_then(Sx::atom).unwrap_or("");
        let mut h = head(&desc[1..])?;
        h.import = Some((module, field));
        self.item(kw, h, f.pos())
    }

    /// A func, table, memory or global field, imported or defined.
    fn item(&mut self, kw: &str, h: Head<'a>, pos: Pos) -> Result<()> {
        let (kind, idx) = match kw {
            "func" => {
                let idx = self.funcs.define(h.id, pos)?;
                let mut i = 0;
                let (ty, param_names) = self.typeuse(h.rest, &mut i)?;
                if let Some((m, n)) = &h.import {
                    let mut e = Vec::new();
                    name(&mut e, m);
                    name(&mut e, n);
                    e.push(0);
                    uleb(&mut e, ty as u64);
                    self.imports.push(e);
                } else {
                    self.func_defs.push(FuncDef { ty, param_names, body: &h.rest[i..] });
                }
                (0, idx)
            }
            "table" => {
                let idx = self.tables.define(h.id, pos)?;
                let mut desc = Vec::new();
                // `(table funcref (elem $f ...))` sizes the table to its elements.
                if let Some(elem) = h.rest.get(1).filter(|s| s.head() == Some("elem")) {
                    let items = &elem.list().expect("list")[1..];
                    desc.push(Self::reftype(h.rest.first(), pos)?);
                    desc.push(1);
                    uleb(&mut desc, items.len() as u64);
                    uleb(&mut desc, items.len() as u64);
                    self.inline_elems.push((idx, items));
                } else {
                    let (lim, n) = Self::limits(h.rest, pos)?;
                    desc.push(Self::reftype(h.rest.get(n), pos)?);
                    desc.extend_from_slice(&lim);
                }
                self.push_import_or(h.import.as_ref(), 1, desc, |m, d| m.table_defs.push(d));
                (1, idx)
            }
            "memory" => {
                let idx = self.mems.define(h.id, pos)?;
                let mut desc = Vec::new();
                if let Some(data) = h.rest.first().filter(|s| s.head() == Some("data")) {
                    let items = &data.list().expect("list")[1..];
                    let len = strings(items)?.len() as u64;
                    let pages = len.div_ceil(65536);
                    desc.push(1);
                    uleb(&mut desc, pages);
                    uleb(&mut desc, pages);
                    self.inline_datas.push((idx, items));
                } else {
                    desc = Self::limits(h.rest, pos)?.0;
                }
                self.push_import_or(h.import.as_ref(), 2, desc, |m, d| m.mem_defs.push(d));
                (2, idx)
            }
            "global" => {
                let idx = self.globals.define(h.id, pos)?;
                let t = h.rest.first().ok_or_else(|| Error::at(pos, "expected a global type"))?;
                let ty = Self::globaltype(t)?;
                if h.import.is_some() {
                    self.push_import_or(h.import.as_ref(), 3, ty.to_vec(), |_, _| {});
                } else {
                    self.global_defs.push(GlobalDef { ty, init: &h.rest[1..], pos });
                }
                (3, idx)
            }
            other => return Err(Error::at(pos, format!("unknown import kind {other}"))),
        };
        for e in h.exports {
            self.exports.push((e, kind, idx));
        }
        Ok(())
    }

    fn push_import_or(
        &mut self,
        import: Option<&(Vec<u8>, Vec<u8>)>,
        kind: u8,
        desc: Vec<u8>,
        def: impl FnOnce(&mut Self, Vec<u8>),
    ) {
        match import {
            Some((m, n)) => {
                let mut e = Vec::new();
                name(&mut e, m);
                name(&mut e, n);
                e.push(kind);
                e.extend_from_slice(&desc);
                self.imports.push(e);
            }
            None => def(self, desc),
        }
    }

    /// A constant expression: `(offset instr*)`, one folded instruction, or flat instructions.
    fn const_expr(&mut self, items: &[Sx]) -> Result<Vec<u8>> {
        let mut enc = Body::default();
        enc.instrs(self, items)?;
        enc.out.push(0x0b);
        Ok(enc.out)
    }

    fn offset(&mut self, s: &Sx) -> Result<Vec<u8>> {
        if s.head() == Some("offset") {
            self.const_expr(&s.list().expect("list")[1..])
        } else {
            self.const_expr(std::slice::from_ref(s))
        }
    }

    fn elem(&mut self, f: &Sx) -> Result<()> {
        let l = f.list().expect("list");
        let mut i = 1;
        if l.get(i).and_then(Sx::atom).is_some_and(|a| a.starts_with('$')) {
            i += 1;
        }
        // passive
        let mut mode = 1;
        let mut table = None;
        let mut offset = None;
        if l.get(i).and_then(Sx::atom) == Some("declare") {
            mode = 3;
            i += 1;
        } else {
            if let Some(t) = l.get(i).filter(|s| s.head() == Some("table")) {
                let tl = t.list().expect("list");
                table = Some(
                    self.tables.resolve(tl.get(1).ok_or_else(|| Error::at(t.pos(), "expected a table"))?, "table")?,
                );
                i += 1;
            }
            if let Some(o) = l.get(i).filter(|s| {
                s.list().is_some() && !matches!(s.head(), Some("item") | Some("ref.func") | Some("ref.null"))
            }) {
                offset = Some(self.offset(o)?);
                mode = 0;
                i += 1;
            }
        }
        // Element list: `func idx*`, bare `idx*`, or `reftype expr*`.
        let mut exprs = None;
        let mut reftype = 0x70;
        match l.get(i).and_then(Sx::atom) {
            Some("func") => i += 1,
            Some("funcref") | Some("externref") => {
                reftype = Self::reftype(l.get(i), f.pos())?;
                i += 1;
                let mut v = Vec::new();
                for item in &l[i..] {
                    let inner = if item.head() == Some("item") {
                        &item.list().expect("list")[1..]
                    } else {
                        std::slice::from_ref(item)
                    };
                    v.push(self.const_expr(inner)?);
                }
                exprs = Some(v);
            }
            _ => {}
        }
        let mut seg = Vec::new();
        let explicit_table = table.is_some_and(|t| t != 0);
        let flag = match (mode, explicit_table, exprs.is_some()) {
            (0, false, false) => 0,
            (1, _, false) => 1,
            (0, true, false) => 2,
            (3, _, false) => 3,
            (0, false, true) => 4,
            (1, _, true) => 5,
            (0, true, true) => 6,
            _ => 7,
        };
        seg.push(flag);
        if flag == 2 || flag == 6 {
            uleb(&mut seg, table.unwrap_or(0) as u64);
        }
        if let Some(o) = &offset {
            seg.extend_from_slice(o);
        }
        match &exprs {
            None => {
                if flag != 0 {
                    // elemkind funcref
                    seg.push(0);
                }
                uleb(&mut seg, (l.len() - i) as u64);
                for item in &l[i..] {
                    uleb(&mut seg, self.funcs.resolve(item, "function")? as u64);
                }
            }
            Some(v) => {
                if flag != 4 {
                    seg.push(reftype);
                }
                uleb(&mut seg, v.len() as u64);
                for e in v {
                    seg.extend_from_slice(e);
                }
            }
        }
        self.elem_segs.push(seg);
        Ok(())
    }

    fn data(&mut self, f: &Sx) -> Result<()> {
        let l = f.list().expect("list");
        let mut i = 1;
        if l.get(i).and_then(Sx::atom).is_some_and(|a| a.starts_with('$')) {
            i += 1;
        }
        let mut mem = None;
        if let Some(m) = l.get(i).filter(|s| s.head() == Some("memory")) {
            let ml = m.list().expect("list");
            mem = Some(self.mems.resolve(ml.get(1).ok_or_else(|| Error::at(m.pos(), "expected a memory"))?, "memory")?);
            i += 1;
        }
        let mut seg = Vec::new();
        match l.get(i).filter(|s| s.list().is_some()) {
            Some(o) => {
                let expr = self.offset(o)?;
                i += 1;
                match mem.filter(|m| *m != 0) {
                    Some(m) => {
                        seg.push(2);
                        uleb(&mut seg, m as u64);
                    }
                    None => seg.push(0),
                }
                seg.extend_from_slice(&expr);
            }
            None => seg.push(1),
        }
        name(&mut seg, &strings(&l[i..])?);
        self.data_segs.push(seg);
        Ok(())
    }

    fn encode(mut self) -> Result<Vec<u8>> {
        let mut out = b"\0asm\x01\0\0\0".to_vec();
        // Bodies first: they may add implicit types and mark the data count as needed.
        let defs = std::mem::take(&mut self.func_defs);
        let mut code = Vec::new();
        let mut func_types = Vec::new();
        let mut err = None;
        for d in &defs {
            func_types.push(d.ty);
            match Body::function(&mut self, d) {
                Ok(b) => code.push(b),
                Err(e) => {
                    err.get_or_insert(e);
                }
            }
        }
        let globals = std::mem::take(&mut self.global_defs);
        let mut global_bytes = Vec::new();
        for g in &globals {
            match self.const_expr(g.init) {
                Ok(e) => {
                    let mut b = g.ty.to_vec();
                    b.extend_from_slice(&e);
                    global_bytes.push(b);
                }
                Err(e) => {
                    err.get_or_insert(Error::at(g.pos, e.msg));
                }
            }
        }
        if let Some(e) = err {
            return Err(e);
        }
        let section = |out: &mut Vec<u8>, id: u8, items: &[Vec<u8>]| {
            if items.is_empty() {
                return;
            }
            let mut body = Vec::new();
            uleb(&mut body, items.len() as u64);
            for it in items {
                body.extend_from_slice(it);
            }
            out.push(id);
            uleb(out, body.len() as u64);
            out.extend_from_slice(&body);
        };
        let types: Vec<Vec<u8>> = self
            .types
            .iter()
            .map(|t| {
                let mut b = vec![0x60];
                name(&mut b, &t.params);
                name(&mut b, &t.results);
                b
            })
            .collect();
        section(&mut out, 1, &types);
        section(&mut out, 2, &self.imports);
        let funcs: Vec<Vec<u8>> = func_types
            .iter()
            .map(|t| {
                let mut b = Vec::new();
                uleb(&mut b, *t as u64);
                b
            })
            .collect();
        section(&mut out, 3, &funcs);
        section(&mut out, 4, &self.table_defs);
        section(&mut out, 5, &self.mem_defs);
        section(&mut out, 6, &global_bytes);
        let exports: Vec<Vec<u8>> = self
            .exports
            .iter()
            .map(|(n, k, i)| {
                let mut b = Vec::new();
                name(&mut b, n);
                b.push(*k);
                uleb(&mut b, *i as u64);
                b
            })
            .collect();
        section(&mut out, 7, &exports);
        if let Some(s) = self.start {
            let mut b = Vec::new();
            uleb(&mut b, s as u64);
            out.push(8);
            uleb(&mut out, b.len() as u64);
            out.extend_from_slice(&b);
        }
        section(&mut out, 9, &self.elem_segs);
        if self.uses_data_count {
            let mut b = Vec::new();
            uleb(&mut b, self.data_segs.len() as u64);
            out.push(12);
            uleb(&mut out, b.len() as u64);
            out.extend_from_slice(&b);
        }
        section(&mut out, 10, &code);
        section(&mut out, 11, &self.data_segs);
        Ok(out)
    }
}

/// One function body or constant expression being encoded.
#[derive(Default)]
struct Body {
    out: Vec<u8>,
    labels: Vec<Option<String>>,
    locals: HashMap<String, u32>,
}

impl Body {
    fn function(m: &mut Module<'_>, d: &FuncDef<'_>) -> Result<Vec<u8>> {
        let mut b = Body::default();
        let mut n = 0u32;
        for p in &d.param_names {
            if let Some(p) = p {
                b.locals.insert(p.clone(), n);
            }
            n += 1;
        }
        let mut groups: Vec<(u32, u8)> = Vec::new();
        let mut i = 0;
        while let Some(item) = d.body.get(i).filter(|s| s.head() == Some("local")) {
            let l = &item.list().expect("list")[1..];
            let mut push = |t: u8| match groups.last_mut() {
                Some((c, lt)) if *lt == t => *c += 1,
                _ => groups.push((1, t)),
            };
            if let Some(id) = l.first().and_then(Sx::atom).filter(|a| a.starts_with('$')) {
                let t = valtype(l.get(1).ok_or_else(|| Error::at(item.pos(), "expected a local type"))?)?;
                b.locals.insert(id.to_string(), n);
                push(t);
                n += 1;
            } else {
                for t in l {
                    push(valtype(t)?);
                    n += 1;
                }
            }
            i += 1;
        }
        uleb(&mut b.out, groups.len() as u64);
        for (c, t) in &groups {
            uleb(&mut b.out, *c as u64);
            b.out.push(*t);
        }
        b.instrs(m, &d.body[i..])?;
        if !b.labels.is_empty() {
            return Err(Error::plain("block without end"));
        }
        b.out.push(0x0b);
        let mut sized = Vec::new();
        uleb(&mut sized, b.out.len() as u64);
        sized.extend_from_slice(&b.out);
        Ok(sized)
    }

    fn label(&self, s: &Sx) -> Result<u32> {
        let a = s.atom().ok_or_else(|| Error::at(s.pos(), "expected a label"))?;
        if a.starts_with('$') {
            let pos = self
                .labels
                .iter()
                .rposition(|l| l.as_deref() == Some(a))
                .ok_or_else(|| Error::at(s.pos(), format!("unknown label {a}")))?;
            Ok((self.labels.len() - 1 - pos) as u32)
        } else {
            num::u32(a).ok_or_else(|| Error::at(s.pos(), "bad label"))
        }
    }

    fn local(&self, s: &Sx) -> Result<u32> {
        let a = s.atom().ok_or_else(|| Error::at(s.pos(), "expected a local"))?;
        if a.starts_with('$') {
            self.locals.get(a).copied().ok_or_else(|| Error::at(s.pos(), format!("unknown local {a}")))
        } else {
            num::u32(a).ok_or_else(|| Error::at(s.pos(), "bad local index"))
        }
    }

    /// Optional `$label` after block, loop, if; returns it.
    fn opt_label(items: &[Sx], i: &mut usize) -> Option<String> {
        let l = items.get(*i).and_then(Sx::atom).filter(|a| a.starts_with('$'))?;
        *i += 1;
        Some(l.to_string())
    }

    fn blocktype(m: &mut Module<'_>, items: &[Sx], i: &mut usize, out: &mut Vec<u8>) -> Result<()> {
        let start = *i;
        while items.get(*i).is_some_and(|s| matches!(s.head(), Some("type") | Some("param") | Some("result"))) {
            *i += 1;
        }
        let used = &items[start..*i];
        if used.is_empty() {
            out.push(0x40);
            return Ok(());
        }
        if used.iter().all(|s| s.head() == Some("result")) {
            let mut results = Vec::new();
            for r in used {
                for t in &r.list().expect("list")[1..] {
                    results.push(valtype(t)?);
                }
            }
            match results.as_slice() {
                [] => {
                    out.push(0x40);
                    return Ok(());
                }
                [t] => {
                    out.push(*t);
                    return Ok(());
                }
                _ => {}
            }
        }
        let mut j = 0;
        let (idx, _) = m.typeuse(used, &mut j)?;
        sleb(out, idx as i64);
        Ok(())
    }

    fn instrs(&mut self, m: &mut Module<'_>, items: &[Sx]) -> Result<()> {
        let mut i = 0;
        while i < items.len() {
            let item = &items[i];
            i += 1;
            match item {
                Sx::List(..) => self.folded(m, item)?,
                Sx::Str(_, p) => return Err(Error::at(*p, "unexpected string")),
                Sx::Atom(op, pos) => {
                    let (prefix, code, imm) =
                        ops::lookup(op).ok_or_else(|| Error::at(*pos, format!("unknown instruction {op}")))?;
                    match imm {
                        Imm::Block => {
                            let label = Self::opt_label(items, &mut i);
                            self.out.push(code as u8);
                            Self::blocktype(m, items, &mut i, &mut self.out)?;
                            self.labels.push(label);
                        }
                        Imm::Else => {
                            Self::opt_label(items, &mut i);
                            self.out.push(0x05);
                        }
                        Imm::End => {
                            Self::opt_label(items, &mut i);
                            self.labels.pop().ok_or_else(|| Error::at(*pos, "end without a block"))?;
                            self.out.push(0x0b);
                        }
                        _ => {
                            let mut imms = Vec::new();
                            let code = self.immediates(m, op, code, imm, items, &mut i, *pos, &mut imms)?;
                            self.emit(prefix, code, &imms);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn emit(&mut self, prefix: Option<u8>, code: u32, imms: &[u8]) {
        match prefix {
            Some(p) => {
                self.out.push(p);
                uleb(&mut self.out, code as u64);
            }
            None => self.out.push(code as u8),
        }
        self.out.extend_from_slice(imms);
    }

    fn folded(&mut self, m: &mut Module<'_>, s: &Sx) -> Result<()> {
        let l = s.list().expect("list");
        let (op, pos) = match l.first() {
            Some(Sx::Atom(a, p)) => (a.as_str(), *p),
            _ => return Err(Error::at(s.pos(), "expected an instruction")),
        };
        let (prefix, code, imm) = ops::lookup(op).ok_or_else(|| Error::at(pos, format!("unknown instruction {op}")))?;
        let mut i = 1;
        match (op, imm) {
            ("block" | "loop", _) => {
                let label = Self::opt_label(l, &mut i);
                self.out.push(code as u8);
                Self::blocktype(m, l, &mut i, &mut self.out)?;
                self.labels.push(label);
                self.instrs(m, &l[i..])?;
                self.labels.pop();
                self.out.push(0x0b);
            }
            ("if", _) => {
                let label = Self::opt_label(l, &mut i);
                let mut bt = Vec::new();
                Self::blocktype(m, l, &mut i, &mut bt)?;
                while let Some(c) = l.get(i).filter(|s| !matches!(s.head(), Some("then") | Some("else"))) {
                    if c.list().is_none() {
                        return Err(Error::at(c.pos(), "expected a folded condition"));
                    }
                    self.folded(m, c)?;
                    i += 1;
                }
                self.out.push(0x04);
                self.out.extend_from_slice(&bt);
                self.labels.push(label);
                if let Some(t) = l.get(i).filter(|s| s.head() == Some("then")) {
                    self.instrs(m, &t.list().expect("list")[1..])?;
                    i += 1;
                } else {
                    return Err(Error::at(s.pos(), "expected (then ...)"));
                }
                if let Some(e) = l.get(i).filter(|s| s.head() == Some("else")) {
                    self.out.push(0x05);
                    self.instrs(m, &e.list().expect("list")[1..])?;
                    i += 1;
                }
                if let Some(extra) = l.get(i) {
                    return Err(Error::at(extra.pos(), "unexpected item after (else ...)"));
                }
                self.labels.pop();
                self.out.push(0x0b);
            }
            (_, Imm::Else | Imm::End) => return Err(Error::at(pos, format!("{op} cannot be folded"))),
            _ => {
                let mut imms = Vec::new();
                let code = self.immediates(m, op, code, imm, l, &mut i, pos, &mut imms)?;
                for arg in &l[i..] {
                    if arg.list().is_none() {
                        return Err(Error::at(arg.pos(), "expected a folded instruction"));
                    }
                    self.folded(m, arg)?;
                }
                self.emit(prefix, code, &imms);
            }
        }
        Ok(())
    }

    /// Reads an instruction's immediates from `items[*i..]` into `out`; returns the opcode (select may change it).
    #[allow(clippy::too_many_arguments)]
    fn immediates(
        &mut self,
        m: &mut Module<'_>,
        op: &str,
        code: u32,
        imm: Imm,
        items: &[Sx],
        i: &mut usize,
        pos: Pos,
        out: &mut Vec<u8>,
    ) -> Result<u32> {
        let next_idx = |i: &mut usize| -> Option<&Sx> {
            let s = items.get(*i).filter(|s| s.atom().is_some_and(is_idx))?;
            *i += 1;
            Some(s)
        };
        let need = |i: &mut usize, what: &str| -> Result<&Sx> {
            let s = items
                .get(*i)
                .filter(|s| s.atom().is_some())
                .ok_or_else(|| Error::at(pos, format!("{op} needs {what}")))?;
            *i += 1;
            Ok(s)
        };
        match imm {
            Imm::None | Imm::Block | Imm::Else | Imm::End => {}
            Imm::Label => uleb(out, self.label(need(i, "a label")?)? as u64),
            Imm::BrTable => {
                let mut ls = Vec::new();
                while let Some(s) = next_idx(i) {
                    ls.push(self.label(s)?);
                }
                let default = ls.pop().ok_or_else(|| Error::at(pos, "br_table needs labels"))?;
                uleb(out, ls.len() as u64);
                for l in ls {
                    uleb(out, l as u64);
                }
                uleb(out, default as u64);
            }
            Imm::Func => uleb(out, m.funcs.resolve(need(i, "a function")?, "function")? as u64),
            Imm::CallIndirect => {
                let table = match next_idx(i) {
                    Some(s) => m.tables.resolve(s, "table")?,
                    None => 0,
                };
                let (ty, _) = m.typeuse(items, i)?;
                uleb(out, ty as u64);
                uleb(out, table as u64);
            }
            Imm::Local => uleb(out, self.local(need(i, "a local")?)? as u64),
            Imm::Global => uleb(out, m.globals.resolve(need(i, "a global")?, "global")? as u64),
            Imm::Table => {
                let t = match next_idx(i) {
                    Some(s) => m.tables.resolve(s, "table")?,
                    None => 0,
                };
                uleb(out, t as u64);
            }
            Imm::Mem(natural) => {
                let mem = match next_idx(i) {
                    Some(s) => m.mems.resolve(s, "memory")?,
                    None => 0,
                };
                let mut offset = 0u64;
                let mut align = natural;
                while let Some(a) = items.get(*i).and_then(Sx::atom) {
                    if let Some(v) = a.strip_prefix("offset=") {
                        offset = num::u64(v).ok_or_else(|| Error::at(pos, "bad offset"))?;
                    } else if let Some(v) = a.strip_prefix("align=") {
                        let v = num::u64(v)
                            .filter(|v| v.is_power_of_two())
                            .ok_or_else(|| Error::at(pos, "alignment must be a power of two"))?;
                        align = v.trailing_zeros();
                    } else {
                        break;
                    }
                    *i += 1;
                }
                if mem != 0 {
                    // Multi-memory: bit 6 of the alignment field says a memory index follows.
                    uleb(out, (align | 0x40) as u64);
                    uleb(out, mem as u64);
                } else {
                    uleb(out, align as u64);
                }
                uleb(out, offset);
            }
            Imm::MemIdx => {
                let mem = match next_idx(i) {
                    Some(s) => m.mems.resolve(s, "memory")?,
                    None => 0,
                };
                uleb(out, mem as u64);
            }
            Imm::I32 => {
                let s = need(i, "a value")?;
                sleb(
                    out,
                    num::i32(s.atom().expect("atom")).ok_or_else(|| Error::at(s.pos(), "bad i32 literal"))? as i64,
                );
            }
            Imm::I64 => {
                let s = need(i, "a value")?;
                sleb(out, num::i64(s.atom().expect("atom")).ok_or_else(|| Error::at(s.pos(), "bad i64 literal"))?);
            }
            Imm::F32 => {
                let s = need(i, "a value")?;
                out.extend_from_slice(
                    &num::f32_bits(s.atom().expect("atom"))
                        .ok_or_else(|| Error::at(s.pos(), "bad f32 literal"))?
                        .to_le_bytes(),
                );
            }
            Imm::F64 => {
                let s = need(i, "a value")?;
                out.extend_from_slice(
                    &num::f64_bits(s.atom().expect("atom"))
                        .ok_or_else(|| Error::at(s.pos(), "bad f64 literal"))?
                        .to_le_bytes(),
                );
            }
            Imm::Select => {
                let mut types = Vec::new();
                while let Some(r) = items.get(*i).filter(|s| s.head() == Some("result")) {
                    for t in &r.list().expect("list")[1..] {
                        types.push(valtype(t)?);
                    }
                    *i += 1;
                }
                if !types.is_empty() {
                    name(out, &types);
                    return Ok(0x1c);
                }
            }
            Imm::HeapType => {
                let s = need(i, "a heap type")?;
                out.push(match s.atom() {
                    Some("func") => 0x70,
                    Some("extern") => 0x6f,
                    _ => return Err(Error::at(s.pos(), "expected func or extern")),
                });
            }
            Imm::MemInit => {
                m.uses_data_count = true;
                let first = next_idx(i).ok_or_else(|| Error::at(pos, "memory.init needs a data segment"))?;
                let (mem, data) = match next_idx(i) {
                    Some(second) => (m.mems.resolve(first, "memory")?, m.datas.resolve(second, "data segment")?),
                    None => (0, m.datas.resolve(first, "data segment")?),
                };
                uleb(out, data as u64);
                uleb(out, mem as u64);
            }
            Imm::DataIdx => {
                m.uses_data_count = true;
                uleb(out, m.datas.resolve(need(i, "a data segment")?, "data segment")? as u64);
            }
            Imm::MemCopy => {
                let a = next_idx(i).map(|s| m.mems.resolve(s, "memory")).transpose()?.unwrap_or(0);
                let b = next_idx(i).map(|s| m.mems.resolve(s, "memory")).transpose()?.unwrap_or(0);
                uleb(out, a as u64);
                uleb(out, b as u64);
            }
            Imm::TableInit => {
                let first = next_idx(i).ok_or_else(|| Error::at(pos, "table.init needs an element segment"))?;
                let (table, elem) = match next_idx(i) {
                    Some(second) => (m.tables.resolve(first, "table")?, m.elems.resolve(second, "element segment")?),
                    None => (0, m.elems.resolve(first, "element segment")?),
                };
                uleb(out, elem as u64);
                uleb(out, table as u64);
            }
            Imm::ElemIdx => uleb(out, m.elems.resolve(need(i, "an element segment")?, "element segment")? as u64),
            Imm::TableCopy => {
                let a = next_idx(i).map(|s| m.tables.resolve(s, "table")).transpose()?.unwrap_or(0);
                let b = next_idx(i).map(|s| m.tables.resolve(s, "table")).transpose()?.unwrap_or(0);
                uleb(out, a as u64);
                uleb(out, b as u64);
            }
        }
        Ok(code)
    }
}
