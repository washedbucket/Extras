//! HLSL (Shader Model 5, for Direct3D 11 and 12) and MSL (for Metal) output for one compute entry point. Both are
//! C-like, so one generator serves both with a few `match` arms for the spelling of intrinsics.
//!
//! Buffers are raw words in both: `ByteAddressBuffer` / `RWByteAddressBuffer` in HLSL and `device uint*` in MSL.
//! Every access goes through `ldw` / `stw`, which check the address against the buffer's size (passed in a small
//! "meta" constant array, together with the dispatch size) so out-of-range reads give zero and writes are dropped,
//! as WebGPU requires. Struct layouts come from the typed module, never from the target language.
//!
//! Metal functions cannot see globals, so each user function takes all buffers, the meta array and the private and
//! workgroup variables as extra parameters (`CTXP`/`CTXA` below); HLSL has real globals and takes none.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use super::Error;
use super::ir::*;
use super::spirv::{BindingKind, reachable_functions, used_globals};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dialect {
    /// HLSL for Direct3D 11: read-only buffers are `ByteAddressBuffer` (`t#`), read-write ones `RWByteAddressBuffer` (`u#`).
    Hlsl,
    /// HLSL for Direct3D 12: every buffer is a `RWByteAddressBuffer` (`u#`, numbered by slot), so a buffer never changes
    /// state between a read-only and a read-write binding.
    HlslUav,
    Msl,
    /// C++ for NVRTC (CUDA) and hipRTC (AMD HIP).
    Cuda,
    /// GLSL 4.30 compute for OpenGL.
    Glsl,
}

/// One buffer binding of the shader.
#[derive(Clone, Debug)]
pub struct Slot {
    pub group: u32,
    pub binding: u32,
    pub kind: BindingKind,
    pub min_size: u64,
    /// Position among all slots: the Metal buffer index and the place of its byte size in the meta array.
    pub index: u32,
    /// HLSL register number: `t#` for read-only slots, `u#` for read-write ones, each numbered from 0 (all `u#` by slot
    /// index in `Dialect::HlslUav`).
    pub register: u32,
}

impl Slot {
    pub fn read_write(&self) -> bool {
        self.kind == BindingKind::StorageReadWrite
    }
}

pub struct Shader {
    pub text: String,
    pub slots: Vec<Slot>,
    pub workgroup_size: [u32; 3],
    /// Size of the meta array in words (a multiple of 4): one byte size per slot, then the workgroup counts of the
    /// dispatch, then padding. HLSL reads it from `cbuffer Meta : register(b0)`, MSL from `[[buffer(slots)]]`.
    pub meta_words: u32,
}

fn err<T>(msg: impl Into<String>) -> Result<T, Error> {
    Err(Error::new(0, msg))
}

pub fn emit(m: &Module, entry: usize, d: Dialect) -> Result<Shader, Error> {
    let Some(info) = &m.functions[entry].entry else { return err("not an entry point") };
    let funcs = reachable_functions(m, entry);
    let used = used_globals(m, &funcs);
    let mut slots: Vec<(usize, Slot)> = Vec::new();
    for (gi, g) in m.globals.iter().enumerate() {
        let Some((group, binding)) = g.binding else { continue };
        if !used.contains(&gi) {
            continue;
        }
        let kind = match g.space {
            Space::Uniform => BindingKind::Uniform,
            Space::StorageRead => BindingKind::StorageRead,
            _ => BindingKind::StorageReadWrite,
        };
        let min_size = match &g.ty {
            Type::Array(el, None) => m.stride_of(el) as u64,
            Type::Struct(si) => {
                let st = &m.structs[*si];
                match st.members.last().map(|x| (&x.ty, x.offset)) {
                    Some((Type::Array(el, None), off)) => off as u64 + m.stride_of(el) as u64,
                    _ => st.size as u64,
                }
            }
            other => m.size_of(other) as u64,
        };
        slots.push((gi, Slot { group, binding, kind, min_size, index: 0, register: 0 }));
    }
    slots.sort_by_key(|(_, s)| (s.group, s.binding));
    let (mut t, mut u) = (0, 0);
    for (i, (_, s)) in slots.iter_mut().enumerate() {
        s.index = i as u32;
        if d == Dialect::HlslUav {
            s.register = i as u32;
        } else if s.read_write() {
            s.register = u;
            u += 1;
        } else {
            s.register = t;
            t += 1;
        }
    }
    let meta_words = (slots.len() as u32 + 3).div_ceil(4) * 4;
    let slot_of: HashMap<usize, usize> = slots.iter().enumerate().map(|(i, (g, _))| (*g, i)).collect();
    let mut g = Gen {
        m,
        d,
        types: String::new(),
        helpers: String::new(),
        type_names: HashMap::new(),
        made: HashSet::new(),
        slots: slots.iter().map(|(_, s)| s.clone()).collect(),
        slot_of,
        meta_words,
        out: String::new(),
        loops: Vec::new(),
        switch_depth: 0,
        pre: String::new(),
        tmp: 0,
    };
    g.build(entry, &funcs, &used, info)?;
    let text = g.finish(info.workgroup_size);
    Ok(Shader { text, slots: g.slots, workgroup_size: info.workgroup_size, meta_words })
}

struct LoopCtx {
    cont: Vec<Stmt>,
    break_if: Option<Expr>,
    switch_depth: usize,
}

struct Gen<'a> {
    m: &'a Module,
    d: Dialect,
    /// Struct and array declarations, in dependency order.
    types: String,
    /// Constructor and load/store helper functions.
    helpers: String,
    type_names: HashMap<String, String>,
    made: HashSet<String>,
    slots: Vec<Slot>,
    slot_of: HashMap<usize, usize>,
    meta_words: u32,
    out: String,
    loops: Vec<LoopCtx>,
    switch_depth: usize,
    /// Statements an expression needs before the line that uses it (HLSL has no atomic expression on workgroup memory).
    pre: String,
    tmp: usize,
}

enum Place {
    /// A C lvalue (locals, parameters, private and workgroup variables).
    Val(String),
    /// A location in a buffer: slot, byte address expression, the type found there.
    Buf { slot: usize, addr: String, ty: Type },
}

const CUDA_PRELUDE: &str = include_str!("cuda_prelude.h");
const GLSL_PRELUDE: &str = include_str!("glsl_prelude.glsl");

fn scalar_name(s: Scalar) -> &'static str {
    match s {
        Scalar::Bool => "bool",
        Scalar::I32 => "int",
        Scalar::U32 => "uint",
        Scalar::F32 => "float",
    }
}

fn comp(i: u8) -> char {
    ['x', 'y', 'z', 'w'][i as usize]
}

fn concrete(t: &Type) -> Type {
    match t {
        Type::AbstractInt => Type::I32,
        Type::AbstractFloat => Type::F32,
        o => o.clone(),
    }
}

impl Gen<'_> {
    fn hlsl(&self) -> bool {
        matches!(self.d, Dialect::Hlsl | Dialect::HlslUav)
    }

    fn glsl(&self) -> bool {
        self.d == Dialect::Glsl
    }

    /// Buffers, private and workgroup variables are real globals here.
    fn globals(&self) -> bool {
        self.hlsl() || self.glsl()
    }

    /// A zero assignment to every part of a workgroup variable (GLSL has no `(T)0`).
    fn zero(&mut self, lv: &str, ty: &Type, depth: u32) -> Result<String, Error> {
        Ok(match concrete(ty) {
            Type::Scalar(sc) | Type::Atomic(sc) => {
                let z = match sc {
                    Scalar::U32 => "0u",
                    Scalar::I32 => "0",
                    Scalar::Bool => "false",
                    _ => "0.0",
                };
                format!("{lv} = {z};\n")
            }
            t @ Type::Vector(..) => format!("{lv} = {}(0);\n", self.tn(&t)?),
            Type::Array(el, Some(n)) => {
                let inner = self.zero(&format!("{lv}.v[z{depth}]"), &el, depth + 1)?;
                format!("for (int z{depth} = 0; z{depth} < {n}; z{depth}++) {{\n{inner}}}\n")
            }
            Type::Struct(i) => {
                let members: Vec<Type> = self.m.structs[i].members.iter().map(|m| m.ty.clone()).collect();
                let mut out = String::new();
                for (k, t) in members.iter().enumerate() {
                    out += &self.zero(&format!("{lv}.m{k}"), t, depth)?;
                }
                out
            }
            _ => return err("a workgroup variable of an unsized type"),
        })
    }

    fn cuda(&self) -> bool {
        self.d == Dialect::Cuda
    }

    /// The qualifier every function needs in this dialect.
    fn q(&self) -> &'static str {
        if self.cuda() { "__device__ " } else { "" }
    }

    fn vector(&self, s: Scalar, n: u8) -> String {
        if self.glsl() {
            let p = match s {
                Scalar::U32 => "u",
                Scalar::I32 => "i",
                Scalar::Bool => "b",
                _ => "",
            };
            return format!("{p}vec{n}");
        }
        format!("{}{}{n}", if self.cuda() { "w_" } else { "" }, scalar_name(s))
    }

    /// Extra parameters (Metal only): every buffer, the meta array and the private and workgroup blocks.
    fn ctx_params(&self) -> String {
        if self.globals() {
            return String::new();
        }
        let mut s = String::new();
        for sl in &self.slots {
            let q = self.pointer(sl);
            let _ = write!(s, ", {q} b{}", sl.index);
        }
        s.push_str(if self.cuda() {
            ", const uint* meta, Priv& pv, WG& wg"
        } else {
            ", constant uint* meta, thread Priv& pv, threadgroup WG& wg"
        });
        s
    }

    fn pointer(&self, sl: &Slot) -> &'static str {
        match (self.cuda(), sl.read_write()) {
            (true, true) => "uint*",
            (true, false) => "const uint*",
            (false, true) => "device uint*",
            (false, false) => "const device uint*",
        }
    }

    fn ctx_args(&self) -> String {
        if self.globals() {
            return String::new();
        }
        let mut s = String::new();
        for sl in &self.slots {
            let _ = write!(s, ", b{}", sl.index);
        }
        s.push_str(", meta, pv, wg");
        s
    }

    fn tn(&mut self, t: &Type) -> Result<String, Error> {
        Ok(match t {
            Type::Scalar(s) | Type::Atomic(s) => scalar_name(*s).to_string(),
            Type::Vector(n, s) => self.vector(*s, *n),
            Type::AbstractInt => "int".into(),
            Type::AbstractFloat => "float".into(),
            Type::Array(_, None) => return err("a runtime-sized array cannot be used as a value"),
            Type::Array(e, Some(n)) => {
                let en = self.tn(e)?;
                let key = format!("{en}[{n}]");
                if let Some(name) = self.type_names.get(&key) {
                    return Ok(name.clone());
                }
                let name = format!("A{}", self.type_names.len());
                let _ = writeln!(self.types, "struct {name} {{ {en} v[{n}]; }};");
                self.type_names.insert(key, name.clone());
                name
            }
            Type::Struct(i) => {
                let key = format!("struct {i}");
                if let Some(name) = self.type_names.get(&key) {
                    return Ok(name.clone());
                }
                let mut body = String::new();
                for (k, mem) in self.m.structs[*i].members.iter().enumerate() {
                    let mt = self.tn(&mem.ty)?;
                    let _ = write!(body, " {mt} m{k};");
                }
                let name = format!("S{i}");
                let _ = writeln!(self.types, "struct {name} {{{body} }};");
                self.type_names.insert(key, name.clone());
                name
            }
        })
    }

    fn lit_f32(&self, f: f32) -> String {
        if f.is_finite() {
            format!("{f:?}f")
        } else if self.glsl() {
            format!("as_f({}u)", f.to_bits())
        } else if self.hlsl() {
            format!("asfloat({}u)", f.to_bits())
        } else {
            format!("as_type<float>({}u)", f.to_bits())
        }
    }

    fn constant(&mut self, c: &Const, ty: &Type) -> Result<String, Error> {
        Ok(match c {
            Const::Bool(b) => b.to_string(),
            Const::I32(v) => {
                if *v == i32::MIN {
                    "(-2147483647 - 1)".into()
                } else {
                    format!("{v}")
                }
            }
            Const::U32(v) => format!("{v}u"),
            Const::F32(v) => self.lit_f32(*v),
            Const::AInt(v) => match ty {
                Type::Scalar(Scalar::F32) => self.lit_f32(*v as f32),
                Type::Scalar(Scalar::U32) => format!("{}u", *v as u32),
                _ => self.constant(&Const::I32(*v as i32), ty)?,
            },
            Const::AFloat(v) => self.lit_f32(*v as f32),
            Const::Composite(parts) => {
                let ty = concrete(ty);
                match &ty {
                    Type::Vector(_, s) => {
                        let es =
                            parts.iter().map(|p| self.constant(p, &Type::Scalar(*s))).collect::<Result<Vec<_>, _>>()?;
                        format!("{}({})", self.tn(&ty)?, es.join(", "))
                    }
                    Type::Array(e, _) => {
                        let es = parts.iter().map(|p| self.constant(p, e)).collect::<Result<Vec<_>, _>>()?;
                        let mk = self.maker(&ty)?;
                        format!("{mk}({})", es.join(", "))
                    }
                    Type::Struct(i) => {
                        let tys: Vec<Type> = self.m.structs[*i].members.iter().map(|x| x.ty.clone()).collect();
                        let es =
                            parts.iter().zip(&tys).map(|(p, t)| self.constant(p, t)).collect::<Result<Vec<_>, _>>()?;
                        let mk = self.maker(&ty)?;
                        format!("{mk}({})", es.join(", "))
                    }
                    _ => return err("a composite constant of a scalar type"),
                }
            }
        })
    }

    /// The function that builds an array or struct value from its elements (HLSL has no such expression).
    fn maker(&mut self, ty: &Type) -> Result<String, Error> {
        let tn = self.tn(ty)?;
        let name = format!("mk{tn}");
        if self.made.insert(name.clone()) {
            let (params, body) = match ty {
                Type::Array(e, Some(n)) => {
                    let en = self.tn(e)?;
                    (
                        (0..*n).map(|i| format!("{en} e{i}")).collect::<Vec<_>>().join(", "),
                        (0..*n).map(|i| format!("r.v[{i}] = e{i};")).collect::<Vec<_>>().join(" "),
                    )
                }
                Type::Struct(si) => {
                    let mut ps = Vec::new();
                    let mut bs = Vec::new();
                    let members: Vec<Type> = self.m.structs[*si].members.iter().map(|x| x.ty.clone()).collect();
                    for (k, mt) in members.iter().enumerate() {
                        ps.push(format!("{} e{k}", self.tn(mt)?));
                        bs.push(format!("r.m{k} = e{k};"));
                    }
                    (ps.join(", "), bs.join(" "))
                }
                _ => return err("maker of a non-aggregate"),
            };
            let q = self.q();
            let _ = writeln!(self.helpers, "{q}{tn} {name}({params}) {{ {tn} r; {body} return r; }}");
        }
        Ok(name)
    }

    fn cast(&self, to: &str, x: &str) -> String {
        if self.hlsl() { format!("(({to})({x}))") } else { format!("{to}({x})") }
    }

    fn bits(&self, to: Scalar, x: &str) -> String {
        if self.glsl() {
            let f = match to {
                Scalar::U32 => "as_u",
                Scalar::I32 => "as_i",
                _ => "as_f",
            };
            return format!("{f}({x})");
        }
        match (self.d, to) {
            (Dialect::Msl | Dialect::Cuda, s) => format!("as_type<{}>({x})", scalar_name(s)),
            (_, Scalar::F32) => format!("asfloat({x})"),
            (_, Scalar::I32) => format!("asint({x})"),
            (_, _) => format!("asuint({x})"),
        }
    }

    /// ---- places and buffer access ----
    fn global_place(&mut self, gi: usize) -> Result<Place, Error> {
        let g = &self.m.globals[gi];
        Ok(match g.space {
            Space::Private => Place::Val(if self.globals() { format!("g{gi}") } else { format!("pv.g{gi}") }),
            Space::Workgroup => Place::Val(if self.globals() { format!("g{gi}") } else { format!("wg.g{gi}") }),
            _ => {
                let Some(&slot) = self.slot_of.get(&gi) else { return err("a buffer global without a binding") };
                Place::Buf { slot, addr: "0u".into(), ty: g.ty.clone() }
            }
        })
    }

    fn clamp_index(&mut self, ix: &Expr, n: u32) -> Result<String, Error> {
        if let ExprKind::Const(c) = &ix.kind {
            let v = match c {
                Const::I32(v) => Some(i64::from(*v)),
                Const::U32(v) => Some(i64::from(*v)),
                Const::AInt(v) => Some(*v),
                _ => None,
            };
            if let Some(v) = v {
                return Ok(format!("{}u", v.clamp(0, i64::from(n) - 1)));
            }
        }
        let e = self.expr(ix)?;
        let u = match ix.ty.scalar() {
            Some(Scalar::U32) => e,
            _ => self.bits(Scalar::U32, &e),
        };
        Ok(format!("min({u}, {}u)", n - 1))
    }

    fn index_u32(&mut self, ix: &Expr) -> Result<String, Error> {
        let e = self.expr(ix)?;
        Ok(match ix.ty.scalar() {
            Some(Scalar::U32) => e,
            _ => self.bits(Scalar::U32, &e),
        })
    }

    fn place(&mut self, e: &Expr) -> Result<Option<Place>, Error> {
        Ok(match &e.kind {
            ExprKind::Local(i) => Some(Place::Val(format!("l{i}"))),
            ExprKind::Param(i) => Some(Place::Val(format!("p{i}"))),
            ExprKind::Global(g) => Some(self.global_place(*g)?),
            ExprKind::Member(b, k) => match self.place(b)? {
                Some(Place::Val(s)) => Some(Place::Val(format!("{s}.m{k}"))),
                Some(Place::Buf { slot, addr, ty }) => {
                    let Type::Struct(si) = &ty else { return err("member of a non-struct") };
                    let mem = &self.m.structs[*si].members[*k as usize];
                    Some(Place::Buf { slot, addr: format!("({addr} + {}u)", mem.offset), ty: mem.ty.clone() })
                }
                None => None,
            },
            ExprKind::Index(b, ix) => match self.place(b)? {
                Some(Place::Val(s)) => match concrete(&b.ty) {
                    Type::Array(_, Some(n)) => {
                        let c = self.clamp_index(ix, n)?;
                        Some(Place::Val(format!("{s}.v[{c}]")))
                    }
                    Type::Vector(n, _) => {
                        let c = self.clamp_index(ix, u32::from(n))?;
                        Some(Place::Val(format!("{s}[{c}]")))
                    }
                    _ => return err("indexing a type that is not an array or vector"),
                },
                Some(Place::Buf { slot, addr, ty }) => match ty {
                    Type::Array(el, n) => {
                        let stride = self.m.stride_of(&el);
                        let i = match n {
                            Some(n) => self.clamp_index(ix, n)?,
                            None => self.index_u32(ix)?,
                        };
                        Some(Place::Buf { slot, addr: format!("({addr} + {i} * {stride}u)"), ty: *el })
                    }
                    Type::Vector(n, s) => {
                        let c = self.clamp_index(ix, u32::from(n))?;
                        Some(Place::Buf { slot, addr: format!("({addr} + {c} * 4u)"), ty: Type::Scalar(s) })
                    }
                    _ => return err("indexing a type that is not an array or vector"),
                },
                None => None,
            },
            ExprKind::Swizzle(b, comps) if comps.len() == 1 => match self.place(b)? {
                Some(Place::Val(s)) => Some(Place::Val(format!("{s}.{}", comp(comps[0])))),
                Some(Place::Buf { slot, addr, ty }) => {
                    let Type::Vector(_, s) = ty else { return err("swizzle of a non-vector") };
                    Some(Place::Buf {
                        slot,
                        addr: format!("({addr} + {}u)", u32::from(comps[0]) * 4),
                        ty: Type::Scalar(s),
                    })
                }
                None => None,
            },
            _ => None,
        })
    }

    fn slot_args(&self, slot: usize) -> String {
        format!("b{slot}, SZ({slot})")
    }

    /// The value at a buffer address, rebuilt in the shader's types.
    fn load(&mut self, slot: usize, addr: &str, ty: &Type) -> Result<String, Error> {
        let ty = concrete(ty);
        Ok(match &ty {
            Type::Scalar(s) | Type::Atomic(s) => {
                let ld = if self.hlsl() && (self.slots[slot].read_write() || self.d == Dialect::HlslUav) {
                    "ldwrw"
                } else {
                    "ldw"
                };
                let w = if self.glsl() {
                    format!("ldw{slot}({addr})")
                } else {
                    format!("{ld}({}, {addr})", self.slot_args(slot))
                };
                match s {
                    Scalar::U32 => w,
                    Scalar::Bool => format!("({w} != 0u)"),
                    s => self.bits(*s, &w),
                }
            }
            Type::Vector(n, s) => {
                let parts = (0..*n)
                    .map(|i| self.load(slot, &format!("({addr} + {}u)", u32::from(i) * 4), &Type::Scalar(*s)))
                    .collect::<Result<Vec<_>, _>>()?;
                format!("{}({})", self.tn(&ty)?, parts.join(", "))
            }
            Type::Array(..) | Type::Struct(_) => {
                let tn = self.tn(&ty)?;
                let name = format!("ld{slot}_{tn}");
                if self.made.insert(name.clone()) {
                    let mut body = format!("{tn} r;");
                    match &ty {
                        Type::Array(el, Some(n)) => {
                            let stride = self.m.stride_of(el);
                            for i in 0..*n {
                                let v = self.load(slot, &format!("(a + {}u)", i * stride), el)?;
                                let _ = write!(body, " r.v[{i}] = {v};");
                            }
                        }
                        Type::Struct(si) => {
                            let members: Vec<(Type, u32)> =
                                self.m.structs[*si].members.iter().map(|x| (x.ty.clone(), x.offset)).collect();
                            for (k, (mt, off)) in members.iter().enumerate() {
                                let v = self.load(slot, &format!("(a + {off}u)"), mt)?;
                                let _ = write!(body, " r.m{k} = {v};");
                            }
                        }
                        _ => return err("a runtime-sized array cannot be loaded as a value"),
                    }
                    let (q, ctx) = (self.q(), self.ctx_params());
                    let _ = writeln!(self.helpers, "{q}{tn} {name}(uint a{ctx}) {{ {body} return r; }}");
                }
                format!("{name}({addr}{})", self.ctx_args())
            }
            _ => return err("cannot load this type from a buffer"),
        })
    }

    /// Statement(s) that store `value` (an expression already of type `ty`) at a buffer address.
    fn store(&mut self, slot: usize, addr: &str, ty: &Type, value: &str, ind: &str) -> Result<String, Error> {
        let ty = concrete(ty);
        if !self.slots[slot].read_write() {
            return err("a write to a read-only buffer");
        }
        Ok(match &ty {
            Type::Scalar(s) | Type::Atomic(s) => {
                let w = match s {
                    Scalar::U32 => value.to_string(),
                    Scalar::Bool => format!("(({value}) ? 1u : 0u)"),
                    _ => self.bits(Scalar::U32, value),
                };
                if self.glsl() {
                    format!("{ind}stw{slot}({addr}, {w});\n")
                } else {
                    format!("{ind}stw({}, {addr}, {w});\n", self.slot_args(slot))
                }
            }
            Type::Vector(n, s) => {
                let tn = self.tn(&ty)?;
                let mut out = format!("{ind}{{ {tn} t = {value};\n");
                for i in 0..*n {
                    out += &self.store(
                        slot,
                        &format!("({addr} + {}u)", u32::from(i) * 4),
                        &Type::Scalar(*s),
                        &format!("t.{}", comp(i)),
                        &format!("{ind}  "),
                    )?;
                }
                out + &format!("{ind}}}\n")
            }
            Type::Array(..) | Type::Struct(_) => {
                let tn = self.tn(&ty)?;
                let name = format!("st{slot}_{tn}");
                if self.made.insert(name.clone()) {
                    let mut body = String::new();
                    match &ty {
                        Type::Array(el, Some(n)) => {
                            let stride = self.m.stride_of(el);
                            for i in 0..*n {
                                body += &self.store(
                                    slot,
                                    &format!("(a + {}u)", i * stride),
                                    el,
                                    &format!("v.v[{i}]"),
                                    "  ",
                                )?;
                            }
                        }
                        Type::Struct(si) => {
                            let members: Vec<(Type, u32)> =
                                self.m.structs[*si].members.iter().map(|x| (x.ty.clone(), x.offset)).collect();
                            for (k, (mt, off)) in members.iter().enumerate() {
                                body += &self.store(slot, &format!("(a + {off}u)"), mt, &format!("v.m{k}"), "  ")?;
                            }
                        }
                        _ => return err("a runtime-sized array cannot be stored as a value"),
                    }
                    let (q, ctx) = (self.q(), self.ctx_params());
                    let _ = writeln!(self.helpers, "{q}void {name}(uint a, {tn} v{ctx}) {{\n{body}}}");
                }
                format!("{ind}{name}({addr}, {value}{});\n", self.ctx_args())
            }
            _ => return err("cannot store this type into a buffer"),
        })
    }

    /// ---- expressions ----
    fn expr(&mut self, e: &Expr) -> Result<String, Error> {
        if let Some(p) = self.place(e)? {
            return match p {
                Place::Val(s) => Ok(s),
                Place::Buf { slot, addr, ty } => self.load(slot, &addr, &ty),
            };
        }
        let ty = concrete(&e.ty);
        Ok(match &e.kind {
            ExprKind::Const(c) => self.constant(c, &ty)?,
            ExprKind::Unary(op, a) => {
                let a = self.expr(a)?;
                match op {
                    UnOp::Neg => format!("(-{a})"),
                    UnOp::Not if self.glsl() && ty.lanes() > 1 => format!("not({a})"),
                    UnOp::Not => format!("(!{a})"),
                    UnOp::BitNot => format!("(~{a})"),
                }
            }
            ExprKind::Binary(op, a, b) => self.binary(&ty, *op, a, b)?,
            ExprKind::Call(f, args) => {
                let mut v = Vec::new();
                for a in args {
                    v.push(self.expr(a)?);
                }
                let ctx = self.ctx_args();
                if v.is_empty() {
                    format!("f{f}({})", ctx.trim_start_matches(", "))
                } else {
                    format!("f{f}({}{ctx})", v.join(", "))
                }
            }
            ExprKind::Builtin(b, args) => self.builtin(&ty, *b, args)?,
            ExprKind::Construct(parts) => match &ty {
                Type::Vector(n, _) => {
                    let tn = self.tn(&ty)?;
                    if parts.len() == 1 && parts[0].ty.lanes() == 1 {
                        let x = self.expr(&parts[0])?;
                        self.cast(&tn, &x)
                    } else {
                        let _ = n;
                        let ps = parts.iter().map(|p| self.expr(p)).collect::<Result<Vec<_>, _>>()?;
                        format!("{tn}({})", ps.join(", "))
                    }
                }
                _ => {
                    let ps = parts.iter().map(|p| self.expr(p)).collect::<Result<Vec<_>, _>>()?;
                    let mk = self.maker(&ty)?;
                    format!("{mk}({})", ps.join(", "))
                }
            },
            ExprKind::Convert(a) => self.convert(&ty, a)?,
            ExprKind::Bitcast(a) => {
                let x = self.expr(a)?;
                let (from, to) = (a.ty.scalar(), ty.scalar());
                match (from, to) {
                    (Some(f), Some(t)) if f == t => x,
                    (_, Some(t)) => {
                        if self.globals() {
                            self.bits(t, &x)
                        } else {
                            format!("as_type<{}>({x})", self.tn(&ty)?)
                        }
                    }
                    _ => return err("bitcast of a non-numeric type"),
                }
            }
            ExprKind::Member(a, k) => format!("{}.m{k}", self.expr(a)?),
            ExprKind::Swizzle(a, comps) => {
                let x = self.expr(a)?;
                let sw: String = comps.iter().map(|&c| comp(c)).collect();
                match concrete(&ty) {
                    // C++ has no swizzles: build the vector lane by lane.
                    Type::Vector(_, _) if self.cuda() => {
                        let lanes: Vec<String> = comps.iter().map(|&c| format!("({x}).{}", comp(c))).collect();
                        format!("{}({})", self.tn(&ty)?, lanes.join(", "))
                    }
                    _ => format!("({x}).{sw}"),
                }
            }
            ExprKind::Index(a, ix) => {
                let x = self.expr(a)?;
                match concrete(&a.ty) {
                    Type::Array(_, Some(n)) => format!("({x}).v[{}]", self.clamp_index(ix, n)?),
                    Type::Vector(n, _) => format!("({x})[{}]", self.clamp_index(ix, u32::from(n))?),
                    _ => return err("indexing a value that is not an array or vector"),
                }
            }
            ExprKind::Local(_) | ExprKind::Param(_) | ExprKind::Global(_) => return err("unreachable place"),
        })
    }

    fn splat_to(&mut self, ty: &Type, e: &Expr) -> Result<String, Error> {
        let x = self.expr(e)?;
        if e.ty.lanes() == ty.lanes() {
            return Ok(x);
        }
        let tn = self.tn(ty)?;
        Ok(self.cast(&tn, &x))
    }

    fn binary(&mut self, ty: &Type, op: BinOp, a: &Expr, b: &Expr) -> Result<String, Error> {
        use BinOp::*;
        let operand = if matches!(op, Eq | Ne | Lt | Le | Gt | Ge) { concrete(&a.ty) } else { ty.clone() };
        let sc = operand.scalar().unwrap_or(Scalar::Bool);
        if self.glsl() {
            let vector = matches!(concrete(&a.ty), Type::Vector(..));
            let function = match op {
                Eq if vector => Some("equal"),
                Ne if vector => Some("notEqual"),
                Lt if vector => Some("lessThan"),
                Le if vector => Some("lessThanEqual"),
                Gt if vector => Some("greaterThan"),
                Ge if vector => Some("greaterThanEqual"),
                And if vector && sc == Scalar::Bool => Some("and_b"),
                Or if vector && sc == Scalar::Bool => Some("or_b"),
                Xor if vector && sc == Scalar::Bool => Some("xor_b"),
                _ => None,
            };
            if let Some(f) = function {
                let (l, r) = (self.expr(a)?, self.expr(b)?);
                return Ok(format!("{f}({l}, {r})"));
            }
            // `%` on negative operands is undefined in GLSL; WGSL truncates.
            if op == Rem && sc == Scalar::I32 {
                let l = self.splat_to(ty, a)?;
                let r = self.splat_to(ty, b)?;
                let r = format!("sd({r}, {l})");
                return Ok(format!("({l} - ({l} / {r}) * {r})"));
            }
        }
        Ok(match op {
            Div | Rem if sc != Scalar::F32 => {
                let l = self.splat_to(ty, a)?;
                let r = self.splat_to(ty, b)?;
                let safe = if let ExprKind::Const(c) = &b.kind {
                    matches!(c, Const::U32(v) if *v != 0) || matches!(c, Const::I32(v) if *v != 0 && *v != -1)
                } else {
                    false
                };
                let r = if safe { r } else { format!("sd({r}, {l})") };
                format!("({l} {} {r})", if op == Div { "/" } else { "%" })
            }
            Rem => {
                let f = if self.cuda() { "w_fmod" } else { "fmod" };
                format!("{f}({}, {})", self.expr(a)?, self.expr(b)?)
            }
            Shl | Shr => {
                let (l, r) = (self.expr(a)?, self.expr(b)?);
                format!("({l} {} ({r} & 31u))", if op == Shl { "<<" } else { ">>" })
            }
            And | Or | Xor if sc == Scalar::Bool => {
                let (l, r) = (self.expr(a)?, self.expr(b)?);
                match op {
                    And => format!("({l} && {r})"),
                    Or => format!("({l} || {r})"),
                    _ => format!("({l} != {r})"),
                }
            }
            _ => {
                let l = self.expr(a)?;
                let before = self.pre.len();
                let r = self.expr(b)?;
                if matches!(op, LAnd | LOr) && self.pre.len() != before {
                    return err(
                        "an atomic operation on workgroup memory on the right of && or || is not supported by the Direct3D backends",
                    );
                }
                let o = match op {
                    Add => "+",
                    Sub => "-",
                    Mul => "*",
                    Div => "/",
                    And => "&",
                    Or => "|",
                    Xor => "^",
                    Eq => "==",
                    Ne => "!=",
                    Lt => "<",
                    Le => "<=",
                    Gt => ">",
                    Ge => ">=",
                    LAnd => "&&",
                    LOr => "||",
                    _ => return err("unexpected operator"),
                };
                format!("({l} {o} {r})")
            }
        })
    }

    fn convert(&mut self, ty: &Type, a: &Expr) -> Result<String, Error> {
        let x = self.expr(a)?;
        let (Some(from), Some(to)) = (concrete(&a.ty).scalar(), ty.scalar()) else {
            return err("conversion of a non-numeric type");
        };
        let tn = self.tn(ty)?;
        Ok(match (from, to) {
            (f, t) if f == t => x,
            (Scalar::F32, Scalar::I32) => format!("f2i({x})"),
            (Scalar::F32, Scalar::U32) => format!("f2u({x})"),
            (_, Scalar::Bool) => {
                let zero = if from == Scalar::F32 {
                    "0.0f"
                } else if from == Scalar::U32 {
                    "0u"
                } else {
                    "0"
                };
                format!("({x} != {zero})")
            }
            _ => self.cast(&tn, &x),
        })
    }

    /// An atomic builtin. Buffers go through helper functions that check the bounds; workgroup memory uses the
    /// language's own atomics (in HLSL as statements hoisted before the line, since `Interlocked*` returns void).
    fn atomic(&mut self, b: Builtin, args: &[Expr]) -> Result<String, Error> {
        use Builtin::*;
        let Some(place) = self.place(&args[0])? else { return err("an atomic operation needs a variable") };
        let hl = self.hlsl();
        let signed = |s: Scalar| s == Scalar::I32;
        // Value operand, as the shader's own type.
        let val = if b == AtomicLoad { String::new() } else { self.expr(&args[1])? };
        match place {
            Place::Buf { slot, addr, ty } => {
                let Type::Atomic(s) = concrete(&ty) else { return err("not an atomic") };
                let (to_u, back): (fn(&Self, Scalar, &str) -> String, fn(&Self, Scalar, String) -> String) = (
                    |g, s, v| if s == Scalar::U32 { v.to_string() } else { g.bits(Scalar::U32, v) },
                    |g, s, v| if s == Scalar::U32 { v } else { g.bits(s, &v) },
                );
                let glsl = self.glsl();
                let args = if glsl { String::new() } else { format!("{}, ", self.slot_args(slot)) };
                // Aligned 32-bit loads and stores are atomic on every GPU, so they need no special instruction.
                match b {
                    AtomicLoad => return self.load(slot, &addr, &Type::Scalar(s)),
                    AtomicStore => {
                        let v = to_u(self, s, &val);
                        return Ok(if glsl {
                            format!("stw{slot}({addr}, {v})")
                        } else {
                            format!("stw({args}{addr}, {v})")
                        });
                    }
                    _ => {}
                }
                let (op, v) = match b {
                    AtomicAdd => ("add", to_u(self, s, &val)),
                    AtomicSub => ("add", format!("(0u - {})", to_u(self, s, &val))),
                    AtomicAnd => ("and", to_u(self, s, &val)),
                    AtomicOr => ("or", to_u(self, s, &val)),
                    AtomicXor => ("xor", to_u(self, s, &val)),
                    AtomicExchange => ("exch", to_u(self, s, &val)),
                    AtomicMin => (if signed(s) { "imin" } else { "min" }, to_u(self, s, &val)),
                    AtomicMax => (if signed(s) { "imax" } else { "max" }, to_u(self, s, &val)),
                    _ => return err("unexpected atomic"),
                };
                let name = if glsl { format!("at_{op}{slot}") } else { format!("at_{op}") };
                if self.made.insert(name.clone()) {
                    let head = if hl {
                        "RWByteAddressBuffer b"
                    } else if self.cuda() {
                        "uint* b"
                    } else {
                        "device uint* b"
                    };
                    let ok = "sz >= 4u && a <= sz - 4u";
                    if glsl {
                        let f = match op {
                            "add" => "atomicAdd",
                            "and" => "atomicAnd",
                            "or" => "atomicOr",
                            "xor" => "atomicXor",
                            "exch" => "atomicExchange",
                            "min" | "imin" => "atomicMin",
                            _ => "atomicMax",
                        };
                        // Signed min and max compare the same words as ints, through a compare-and-swap loop.
                        let body = if op == "imin" || op == "imax" {
                            let cmp = if op == "imin" { "<" } else { ">" };
                            format!(
                                "uint c = b{slot}[a >> 2]; for (;;) {{ uint n = (int(v) {cmp} int(c)) ? v : c; uint o = atomicCompSwap(b{slot}[a >> 2], c, n); if (o == c) {{ break; }} c = o; }} return c;"
                            )
                        } else {
                            format!("return {f}(b{slot}[a >> 2], v);")
                        };
                        let _ = writeln!(
                            self.helpers,
                            "uint {name}(uint a, uint v) {{ uint sz = SZ({slot}); if ({ok}) {{ {body} }} return 0u; }}"
                        );
                    } else {
                        let body = if hl {
                            match op {
                                "imin" | "imax" => {
                                    let cmp = if op == "imin" { "<" } else { ">" };
                                    format!(
                                        "uint c = b.Load(a); uint o = 0u; [allow_uav_condition] while (true) {{ uint n = (asint(v) {cmp} asint(c)) ? v : c; b.InterlockedCompareExchange(a, c, n, o); if (o == c) {{ break; }} c = o; }} return c;"
                                    )
                                }
                                _ => {
                                    let m = match op {
                                        "add" => "Add",
                                        "and" => "And",
                                        "or" => "Or",
                                        "xor" => "Xor",
                                        "exch" => "Exchange",
                                        "min" => "Min",
                                        _ => "Max",
                                    };
                                    format!("uint o = 0u; b.Interlocked{m}(a, v, o); return o;")
                                }
                            }
                        } else if self.cuda() {
                            let (f, t) = match op {
                                "imin" => ("Min", "int"),
                                "imax" => ("Max", "int"),
                                "add" => ("Add", "uint"),
                                "and" => ("And", "uint"),
                                "or" => ("Or", "uint"),
                                "xor" => ("Xor", "uint"),
                                "exch" => ("Exch", "uint"),
                                "min" => ("Min", "uint"),
                                _ => ("Max", "uint"),
                            };
                            format!("return uint(atomic{f}(({t}*)(b + (a >> 2)), ({t})v));")
                        } else {
                            let (f, cast) = match op {
                                "imin" => ("min", "int"),
                                "imax" => ("max", "int"),
                                "exch" => ("exchange", "uint"),
                                o => (o, "uint"),
                            };
                            let atomic = if cast == "int" { "atomic_int" } else { "atomic_uint" };
                            let call = if f == "exchange" {
                                "atomic_exchange_explicit".to_string()
                            } else {
                                format!("atomic_fetch_{f}_explicit")
                            };
                            let arg = if cast == "int" { "int(v)" } else { "v" };
                            format!(
                                "return uint({call}((device {atomic}*)(b + (a >> 2)), {arg}, memory_order_relaxed));"
                            )
                        };
                        let q = self.q();
                        let _ = writeln!(
                            self.helpers,
                            "{q}uint {name}({head}, uint sz, uint a, uint v) {{ if ({ok}) {{ {body} }} return 0u; }}"
                        );
                    }
                }
                Ok(back(self, s, format!("{name}({args}{addr}, {v})")))
            }
            Place::Val(lv) => {
                if hl {
                    let t = self.tn(&Type::Scalar(match self.place_scalar(&args[0]) {
                        Some(s) => s,
                        None => return err("not an atomic"),
                    }))?;
                    self.tmp += 1;
                    let o = format!("at{}", self.tmp);
                    let (f, v) = match b {
                        AtomicLoad => ("Or", format!("({t})0")),
                        AtomicStore => ("Exchange", val),
                        AtomicAdd => ("Add", val),
                        AtomicSub => ("Add", format!("(({t})0 - {val})")),
                        AtomicAnd => ("And", val),
                        AtomicOr => ("Or", val),
                        AtomicXor => ("Xor", val),
                        AtomicExchange => ("Exchange", val),
                        AtomicMin => ("Min", val),
                        AtomicMax => ("Max", val),
                        _ => return err("unexpected atomic"),
                    };
                    let _ = writeln!(self.pre, "  {t} {o}; Interlocked{f}({lv}, {v}, {o});");
                    Ok(o)
                } else if self.glsl() {
                    Ok(match b {
                        AtomicLoad => lv,
                        AtomicStore => format!("{lv} = {val}"),
                        AtomicSub => format!("atomicAdd({lv}, -({val}))"),
                        _ => {
                            let f = match b {
                                AtomicAdd => "atomicAdd",
                                AtomicAnd => "atomicAnd",
                                AtomicOr => "atomicOr",
                                AtomicXor => "atomicXor",
                                AtomicMin => "atomicMin",
                                AtomicMax => "atomicMax",
                                AtomicExchange => "atomicExchange",
                                _ => return err("unexpected atomic"),
                            };
                            format!("{f}({lv}, {val})")
                        }
                    })
                } else if self.cuda() {
                    let p = format!("&({lv})");
                    Ok(match b {
                        AtomicLoad => format!("(*(volatile decltype({lv} + 0)*){p})"),
                        AtomicStore => format!("atomicExch({p}, {val})"),
                        _ => {
                            let f = match b {
                                AtomicAdd => "Add",
                                AtomicSub => "Sub",
                                AtomicAnd => "And",
                                AtomicOr => "Or",
                                AtomicXor => "Xor",
                                AtomicMin => "Min",
                                AtomicMax => "Max",
                                AtomicExchange => "Exch",
                                _ => return err("unexpected atomic"),
                            };
                            format!("atomic{f}({p}, {val})")
                        }
                    })
                } else {
                    let Some(s) = self.place_scalar(&args[0]) else { return err("not an atomic") };
                    let at = if signed(s) { "atomic_int" } else { "atomic_uint" };
                    let p = format!("((threadgroup {at}*)&({lv}))");
                    Ok(match b {
                        AtomicLoad => format!("atomic_load_explicit({p}, memory_order_relaxed)"),
                        AtomicStore => format!("atomic_store_explicit({p}, {val}, memory_order_relaxed)"),
                        AtomicExchange => format!("atomic_exchange_explicit({p}, {val}, memory_order_relaxed)"),
                        _ => {
                            let f = match b {
                                AtomicAdd => "add",
                                AtomicSub => "sub",
                                AtomicAnd => "and",
                                AtomicOr => "or",
                                AtomicXor => "xor",
                                AtomicMin => "min",
                                AtomicMax => "max",
                                _ => return err("unexpected atomic"),
                            };
                            format!("atomic_fetch_{f}_explicit({p}, {val}, memory_order_relaxed)")
                        }
                    })
                }
            }
        }
    }

    /// The scalar inside the atomic that a `&x` argument points at.
    fn place_scalar(&self, e: &Expr) -> Option<Scalar> {
        match concrete(&e.ty) {
            Type::Atomic(s) => Some(s),
            _ => None,
        }
    }

    fn builtin(&mut self, ty: &Type, b: Builtin, args: &[Expr]) -> Result<String, Error> {
        use Builtin::*;
        let hl = self.hlsl();
        match b {
            WorkgroupBarrier => {
                return Ok(if self.glsl() {
                    "memoryBarrierShared(); barrier()".into()
                } else if self.cuda() {
                    "__syncthreads()".into()
                } else if hl {
                    "GroupMemoryBarrierWithGroupSync()".into()
                } else {
                    "threadgroup_barrier(mem_flags::mem_threadgroup)".into()
                });
            }
            StorageBarrier => {
                return Ok(if self.glsl() {
                    "memoryBarrierBuffer(); barrier()".into()
                } else if self.cuda() {
                    "__syncthreads()".into()
                } else if hl {
                    "DeviceMemoryBarrierWithGroupSync()".into()
                } else {
                    "threadgroup_barrier(mem_flags::mem_device)".into()
                });
            }
            ArrayLength => {
                let Some(Place::Buf { slot, addr, ty: Type::Array(el, None) }) = self.place(&args[0])? else {
                    return err("arrayLength needs a runtime-sized array in a buffer");
                };
                let stride = self.m.stride_of(&el);
                return Ok(format!("(SZ({slot}) > {addr} ? (SZ({slot}) - {addr}) / {stride}u : 0u)"));
            }
            AtomicLoad | AtomicStore | AtomicAdd | AtomicSub | AtomicMax | AtomicMin | AtomicAnd | AtomicOr
            | AtomicXor | AtomicExchange => return self.atomic(b, args),
            _ => {}
        }
        let a: Vec<String> = args.iter().map(|x| self.expr(x)).collect::<Result<_, _>>()?;
        let sc = args.first().and_then(|x| concrete(&x.ty).scalar()).unwrap_or(Scalar::F32);
        let int = sc != Scalar::F32;
        let prefix = if self.cuda() { "w_" } else { "" };
        let call = |n: &str| format!("{prefix}{n}({})", a.join(", "));
        if self.glsl() {
            let special = match b {
                Atan2 => Some(format!("atan({}, {})", a[0], a[1])),
                Fract => Some(call("fract")),
                InverseSqrt => Some(call("inversesqrt")),
                Round => Some(call("roundEven")),
                Sign if !int => Some(call("sign")),
                Fma => Some(call("fma")),
                CountOneBits => Some(call("popcount")),
                ReverseBits => Some(call("bitfieldReverse")),
                Select => Some(call("sel")),
                Pack2x16Float => Some(call("packHalf2x16")),
                Unpack2x16Float => Some(call("unpackHalf2x16")),
                _ => None,
            };
            if let Some(text) = special {
                return Ok(text);
            }
        }
        Ok(match b {
            Abs => call("abs"),
            Acos => call("acos"),
            Asin => call("asin"),
            Atan => call("atan"),
            Atan2 => call("atan2"),
            Ceil => call("ceil"),
            Cos => call("cos"),
            Cosh => call("cosh"),
            Exp => call("exp"),
            Exp2 => call("exp2"),
            Floor => call("floor"),
            Fract => call(if hl { "frac" } else { "fract" }),
            InverseSqrt => call("rsqrt"),
            Log => call("log"),
            Log2 => call("log2"),
            Round => call(if hl { "round" } else { "rint" }),
            Sign => {
                if int {
                    format!("sgn({})", a[0])
                } else if hl {
                    format!(
                        "((float{})sign({}))",
                        if ty.lanes() > 1 { ty.lanes().to_string() } else { String::new() },
                        a[0]
                    )
                } else {
                    call("sign")
                }
            }
            Sin => call("sin"),
            Sinh => call("sinh"),
            Sqrt => call("sqrt"),
            Tan => call("tan"),
            Tanh => call("tanh"),
            Trunc => call("trunc"),
            Saturate => call("saturate"),
            Pow => call("pow"),
            Step => call("step"),
            Max => call("max"),
            Min => call("min"),
            Clamp => call("clamp"),
            Mix => format!("({a0} + ({a1} - {a0}) * {a2})", a0 = a[0], a1 = a[1], a2 = a[2]),
            Fma => call(if hl { "mad" } else { "fma" }),
            Smoothstep => call("smoothstep"),
            Dot => call("dot"),
            Length => call("length"),
            Distance => call("distance"),
            Normalize => call("normalize"),
            Cross => call("cross"),
            CountOneBits => {
                if hl {
                    if sc == Scalar::I32 { format!("asint(countbits(asuint({})))", a[0]) } else { call("countbits") }
                } else {
                    call("popcount")
                }
            }
            CountLeadingZeros => format!("clz_{}({})", scalar_name(sc), a[0]),
            CountTrailingZeros => format!("ctz_{}({})", scalar_name(sc), a[0]),
            ReverseBits => call(if hl { "reversebits" } else { "reverse_bits" }),
            FirstLeadingBit => format!("flb_{}({})", scalar_name(sc), a[0]),
            FirstTrailingBit => format!("ftb_{}({})", scalar_name(sc), a[0]),
            ExtractBits => format!("extract_{}({})", scalar_name(sc), a.join(", ")),
            InsertBits => format!("insert_{}({})", scalar_name(sc), a.join(", ")),
            Select => {
                if hl {
                    format!("({} ? {} : {})", a[2], a[1], a[0])
                } else {
                    call("select")
                }
            }
            All => call("all"),
            Any => call("any"),
            Pack2x16Float | Unpack2x16Float if self.cuda() => {
                return err("2x16 float packing is not supported on CUDA");
            }
            Pack2x16Float => {
                if hl {
                    format!("(f32tof16(({v}).x) | (f32tof16(({v}).y) << 16u))", v = a[0])
                } else {
                    format!("as_type<uint>(half2({}))", a[0])
                }
            }
            Unpack2x16Float => {
                if hl {
                    format!("float2(f16tof32(({v}) & 0xFFFFu), f16tof32(({v}) >> 16u))", v = a[0])
                } else {
                    format!("float2(as_type<half2>({}))", a[0])
                }
            }
            _ => return err("unsupported builtin"),
        })
    }

    /// ---- statements ----
    fn stmts(&mut self, v: &[Stmt], ind: usize) -> Result<(), Error> {
        for s in v {
            self.stmt(s, ind)?;
        }
        Ok(())
    }

    fn flush_pre(&mut self) {
        let p = std::mem::take(&mut self.pre);
        self.out.push_str(&p);
    }

    fn line(&mut self, ind: usize, s: &str) {
        self.flush_pre();
        for _ in 0..ind {
            self.out.push_str("  ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    fn stmt(&mut self, s: &Stmt, ind: usize) -> Result<(), Error> {
        let pad = "  ".repeat(ind);
        match s {
            Stmt::Init(l, e) => {
                let v = self.expr(e)?;
                self.line(ind, &format!("l{l} = {v};"));
            }
            Stmt::Assign(dst, src) => {
                let v = self.expr(src)?;
                match self.place(dst)? {
                    Some(Place::Val(d)) => self.line(ind, &format!("{d} = {v};")),
                    Some(Place::Buf { slot, addr, ty }) => {
                        let text = self.store(slot, &addr, &ty, &v, &pad)?;
                        self.flush_pre();
                        self.out.push_str(&text);
                    }
                    None => return err("the left side of an assignment is not a place"),
                }
            }
            Stmt::If(c, a, b) => {
                let c = self.expr(c)?;
                self.line(ind, &format!("if ({c}) {{"));
                self.stmts(a, ind + 1)?;
                if b.is_empty() {
                    self.line(ind, "}");
                } else {
                    self.line(ind, "} else {");
                    self.stmts(b, ind + 1)?;
                    self.line(ind, "}");
                }
            }
            Stmt::Loop(body, cont, break_if) => {
                self.line(ind, "for (;;) {");
                self.loops.push(LoopCtx {
                    cont: cont.clone(),
                    break_if: break_if.clone(),
                    switch_depth: self.switch_depth,
                });
                self.stmts(body, ind + 1)?;
                self.stmts(cont, ind + 1)?;
                if let Some(c) = break_if {
                    let c = self.expr(c)?;
                    self.line(ind + 1, &format!("if ({c}) break;"));
                }
                self.loops.pop();
                self.line(ind, "}");
            }
            Stmt::Switch(v, cases) => {
                let v = self.expr(v)?;
                self.line(ind, &format!("switch ({v}) {{"));
                self.switch_depth += 1;
                for (sels, body) in cases {
                    for sel in sels {
                        match sel {
                            Some(n) => self.line(
                                ind + 1,
                                &format!("case {}:", if *n < 0 { format!("({n})") } else { format!("{n}") }),
                            ),
                            None => self.line(ind + 1, "default:"),
                        }
                    }
                    self.line(ind + 1, "{");
                    self.stmts(body, ind + 2)?;
                    self.line(ind + 1, "} break;");
                }
                self.switch_depth -= 1;
                self.line(ind, "}");
            }
            Stmt::Break => self.line(ind, "break;"),
            Stmt::Continue => {
                let Some(l) = self.loops.last() else { return err("continue outside a loop") };
                let (cont, bi, depth) = (l.cont.clone(), l.break_if.clone(), l.switch_depth);
                if (!cont.is_empty() || bi.is_some()) && self.switch_depth > depth && bi.is_some() {
                    return err("continue inside a switch of a loop with `break if` is not supported");
                }
                self.line(ind, "{");
                self.stmts(&cont, ind + 1)?;
                if let Some(c) = bi {
                    let c = self.expr(&c)?;
                    self.line(ind + 1, &format!("if ({c}) break;"));
                }
                self.line(ind + 1, "continue;");
                self.line(ind, "}");
            }
            Stmt::Return(None) | Stmt::Discard => self.line(ind, "return;"),
            Stmt::Return(Some(e)) => {
                let v = self.expr(e)?;
                self.line(ind, &format!("return {v};"));
            }
            Stmt::Expr(e) => {
                let v = self.expr(e)?;
                self.line(ind, &format!("{v};"));
            }
            Stmt::Block(b) => {
                self.line(ind, "{");
                self.stmts(b, ind + 1)?;
                self.line(ind, "}");
            }
        }
        Ok(())
    }

    /// ---- whole module ----
    fn build(&mut self, entry: usize, funcs: &[usize], used: &HashSet<usize>, info: &Entry) -> Result<(), Error> {
        let m = self.m;
        // Prototypes first: WGSL lets a function call one declared later.
        let mut protos = String::new();
        let mut bodies = String::new();
        for &fi in funcs {
            let f = &m.functions[fi];
            let ret = match &f.ret {
                Some(t) => self.tn(t)?,
                None => "void".into(),
            };
            let mut params = Vec::new();
            for (i, p) in f.params.iter().enumerate() {
                params.push(format!("{} p{i}", self.tn(p)?));
            }
            let ctx = self.ctx_params();
            let plist = if params.is_empty() {
                ctx.trim_start_matches(", ").to_string()
            } else {
                format!("{}{ctx}", params.join(", "))
            };
            let q = self.q();
            let _ = writeln!(protos, "{q}{ret} f{fi}({plist});");
            self.out.clear();
            for (i, l) in f.locals.iter().enumerate() {
                let t = self.tn(&l.ty)?;
                self.line(1, &format!("{t} l{i};"));
            }
            self.loops.clear();
            self.stmts(&f.body, 1)?;
            let _ = write!(bodies, "{q}{ret} f{fi}({plist}) {{\n{}}}\n", self.out);
        }
        // Private and workgroup variables.
        let mut globals = String::new();
        let mut priv_fields = String::new();
        let mut wg_fields = String::new();
        let mut wg_zero = String::new();
        let mut priv_init = String::new();
        for (gi, g) in m.globals.iter().enumerate() {
            if !used.contains(&gi) {
                continue;
            }
            if !matches!(g.space, Space::Private | Space::Workgroup) {
                continue;
            }
            let t = self.tn(&g.ty)?;
            match g.space {
                Space::Private => {
                    let init = match &g.init {
                        Some(c) => Some(self.constant(c, &g.ty)?),
                        None => None,
                    };
                    if self.globals() {
                        let storage = if self.glsl() { "" } else { "static " };
                        let _ = writeln!(
                            globals,
                            "{storage}{t} g{gi}{};",
                            init.map(|i| format!(" = {i}")).unwrap_or_default()
                        );
                    } else {
                        let _ = write!(priv_fields, " {t} g{gi};");
                        if let Some(i) = init {
                            let _ = writeln!(priv_init, "  pv.g{gi} = {i};");
                        }
                    }
                }
                Space::Workgroup => {
                    if self.glsl() {
                        let _ = writeln!(globals, "shared {t} g{gi};");
                        let zeros = self.zero(&format!("g{gi}"), &g.ty, 0)?;
                        wg_zero.push_str(&zeros);
                    } else if self.hlsl() {
                        let _ = writeln!(globals, "groupshared {t} g{gi};");
                        wg_zero.push_str(&format!("    g{gi} = ({t})0;\n"));
                    } else {
                        let _ = write!(wg_fields, " {t} g{gi};");
                    }
                }
                _ => {}
            }
        }
        // The entry wrapper.
        let ef = &m.functions[entry];
        let mut args = Vec::new();
        for (i, _) in ef.params.iter().enumerate() {
            let Some((_, which)) = info.inputs.iter().find(|(pi, _)| *pi == i) else {
                return err("an entry parameter without a builtin");
            };
            args.push(match which {
                BuiltinInput::LocalInvocationId => "lid".to_string(),
                BuiltinInput::GlobalInvocationId => "gid".to_string(),
                BuiltinInput::WorkgroupId => "wid".to_string(),
                BuiltinInput::LocalInvocationIndex => "lidx".to_string(),
                BuiltinInput::NumWorkgroups => format!(
                    "{}(SZ({}), SZ({}), SZ({}))",
                    match self.d {
                        Dialect::Cuda => "w_uint3",
                        Dialect::Glsl => "uvec3",
                        _ => "uint3",
                    },
                    self.slots.len(),
                    self.slots.len() + 1,
                    self.slots.len() + 2
                ),
            });
        }
        let call_args = if args.is_empty() {
            self.ctx_args().trim_start_matches(", ").to_string()
        } else {
            format!("{}{}", args.join(", "), self.ctx_args())
        };
        let ws = info.workgroup_size;
        let mut wrapper = String::new();
        if self.hlsl() {
            let _ = write!(
                wrapper,
                "[numthreads({}, {}, {})]\nvoid cs_main(uint3 gid : SV_DispatchThreadID, uint3 lid : SV_GroupThreadID, uint3 wid : SV_GroupID, uint lidx : SV_GroupIndex) {{\n{zero}  f{entry}({call_args});\n}}\n",
                ws[0],
                ws[1],
                ws[2],
                zero = if wg_zero.is_empty() {
                    String::new()
                } else {
                    format!("  if (lidx == 0u) {{\n{wg_zero}  }}\n  GroupMemoryBarrierWithGroupSync();\n")
                }
            );
        } else if self.glsl() {
            let zero = if wg_zero.is_empty() {
                String::new()
            } else {
                format!("if (gl_LocalInvocationIndex == 0u) {{\n{wg_zero}}}\nbarrier();\n")
            };
            // The entry's parameters are spelled like HLSL's; GLSL has them as built-in variables.
            let _ = write!(
                wrapper,
                "layout(local_size_x = {}, local_size_y = {}, local_size_z = {}) in;\nvoid main() {{\nuvec3 gid = gl_GlobalInvocationID;\nuvec3 lid = gl_LocalInvocationID;\nuvec3 wid = gl_WorkGroupID;\nuint lidx = gl_LocalInvocationIndex;\n{zero}  f{entry}({call_args});\n}}\n",
                ws[0], ws[1], ws[2],
            );
        } else if self.cuda() {
            let mut ps = String::new();
            for sl in &self.slots {
                let _ = write!(ps, "{} b{}, ", self.pointer(sl), sl.index);
            }
            let dims = |v: &str| format!("w_uint3({v}.x, {v}.y, {v}.z)");
            let _ = write!(
                wrapper,
                "extern \"C\" __global__ void cs_main({ps}Meta mt) {{\n  const uint* meta = mt.m;\n  const w_uint3 lid = {};\n  const w_uint3 wid = {};\n  const w_uint3 gid(wid.x * {x}u + lid.x, wid.y * {y}u + lid.y, wid.z * {z}u + lid.z);\n  const uint lidx = (lid.z * {y}u + lid.y) * {x}u + lid.x;\n  Priv pv = {{}};\n{priv_init}  __shared__ WG wg;\n  if (lidx == 0u) {{ memset((void*)&wg, 0, sizeof(WG)); }}\n  __syncthreads();\n  f{entry}({call_args});\n}}\n",
                dims("threadIdx"),
                dims("blockIdx"),
                x = ws[0],
                y = ws[1],
                z = ws[2],
            );
        } else {
            let mut ps = String::new();
            for sl in &self.slots {
                let q = if sl.read_write() { "device uint*" } else { "const device uint*" };
                let _ = write!(ps, "{q} b{i} [[buffer({i})]], ", i = sl.index);
            }
            let _ = write!(
                wrapper,
                "kernel void cs_main({ps}constant uint* meta [[buffer({n})]], uint3 gid [[thread_position_in_grid]], uint3 lid [[thread_position_in_threadgroup]], uint3 wid [[threadgroup_position_in_grid]], uint lidx [[thread_index_in_threadgroup]]) {{\n  Priv pv = {{}};\n{priv_init}  threadgroup WG wg;\n  if (lidx == 0u) {{ wg = WG{{}}; }}\n  threadgroup_barrier(mem_flags::mem_threadgroup);\n  f{entry}({call_args});\n}}\n",
                n = self.slots.len()
            );
        }
        self.out = String::new();
        self.out.push_str(&globals);
        let mut head = String::new();
        let mut structs = String::new();
        if self.hlsl() {
            for sl in &self.slots {
                if sl.read_write() || self.d == Dialect::HlslUav {
                    let _ = writeln!(head, "RWByteAddressBuffer b{} : register(u{});", sl.index, sl.register);
                } else {
                    let _ = writeln!(head, "ByteAddressBuffer b{} : register(t{});", sl.index, sl.register);
                }
            }
            let _ = writeln!(head, "cbuffer Meta : register(b0) {{ uint4 meta[{}]; }}", self.meta_words / 4);
            let _ = writeln!(head, "#define SZ(i) (meta[(i) >> 2][(i) & 3])");
        } else if self.glsl() {
            head.push_str("#version 430\n");
            let n = self.slots.len();
            for sl in &self.slots {
                let i = sl.index;
                let q = if sl.read_write() { "" } else { "readonly " };
                let _ = writeln!(head, "layout(std430, binding = {i}) {q}buffer B{i} {{ uint b{i}[]; }};");
            }
            let _ = writeln!(head, "layout(std430, binding = {n}) readonly buffer Meta {{ uint meta[]; }};");
            head.push_str("#define SZ(i) (meta[(i)])\n");
        } else if self.cuda() {
            head.push_str(CUDA_PRELUDE);
            let _ = writeln!(head, "#define SZ(i) (meta[(i)])\nstruct Meta {{ uint m[{}]; }};", self.meta_words);
            let _ =
                writeln!(structs, "struct Priv {{ uint _pad;{priv_fields} }};\nstruct WG {{ uint _pad;{wg_fields} }};");
        } else {
            let _ = writeln!(head, "#include <metal_stdlib>\nusing namespace metal;\n#define SZ(i) (meta[(i)])");
            let _ =
                writeln!(structs, "struct Priv {{ uint _pad;{priv_fields} }};\nstruct WG {{ uint _pad;{wg_fields} }};");
        }
        let prelude = self.prelude();
        self.out =
            format!("{head}{}{structs}{prelude}{}{}{protos}{bodies}{wrapper}", self.types, self.helpers, globals);
        Ok(())
    }

    fn finish(&mut self, _ws: [u32; 3]) -> String {
        std::mem::take(&mut self.out)
    }

    /// Overloaded helpers every shader may need; they are small and unused ones cost nothing.
    fn prelude(&self) -> String {
        // CUDA's helpers are templates in `CUDA_PRELUDE`, included at the top.
        if self.cuda() {
            return String::new();
        }
        if self.glsl() {
            let mut s = GLSL_PRELUDE.to_string();
            for sl in &self.slots {
                let i = sl.index;
                let inside = format!("uint sz = SZ({i}); if (sz >= 4u && a <= sz - 4u)");
                let _ = writeln!(s, "uint ldw{i}(uint a) {{ {inside} {{ return b{i}[a >> 2]; }} return 0u; }}");
                if sl.read_write() {
                    let _ = writeln!(s, "void stw{i}(uint a, uint v) {{ {inside} {{ b{i}[a >> 2] = v; }} }}");
                }
            }
            return s;
        }
        let hl = self.hlsl();
        let mut s = String::new();
        if hl {
            s += "uint ldw(ByteAddressBuffer b, uint sz, uint a) { return (sz >= 4u && a <= sz - 4u) ? b.Load(a) : 0u; }\n";
            s += "uint ldwrw(RWByteAddressBuffer b, uint sz, uint a) { return (sz >= 4u && a <= sz - 4u) ? b.Load(a) : 0u; }\n";
            s += "void stw(RWByteAddressBuffer b, uint sz, uint a, uint v) { if (sz >= 4u && a <= sz - 4u) { b.Store(a, v); } }\n";
        } else {
            s += "uint ldw(const device uint* b, uint sz, uint a) { return (sz >= 4u && a <= sz - 4u) ? b[a >> 2] : 0u; }\n";
            s += "void stw(device uint* b, uint sz, uint a, uint v) { if (sz >= 4u && a <= sz - 4u) { b[a >> 2] = v; } }\n";
        }
        // Scalar versions first, then vectors built lane by lane.
        s += "int sd(int b, int a) { return (b == 0 || (b == -1 && a == (-2147483647 - 1))) ? 1 : b; }\n";
        s += "uint sd(uint b, uint a) { return b == 0u ? 1u : b; }\n";
        s += "int f2i(float x) { return x != x ? 0 : int(clamp(x, -2147483648.0f, 2147483520.0f)); }\n";
        s += "uint f2u(float x) { return x != x ? 0u : uint(clamp(x, 0.0f, 4294967040.0f)); }\n";
        s += "int sgn(int x) { return x > 0 ? 1 : (x < 0 ? -1 : 0); }\n";
        s += "uint sgn(uint x) { return x > 0u ? 1u : 0u; }\n";
        for n in 2..=4 {
            let lanes: Vec<char> = (0..n).map(|i| comp(i as u8)).collect();
            let list = |f: &dyn Fn(char) -> String| lanes.iter().map(|&c| f(c)).collect::<Vec<_>>().join(", ");
            let _ = writeln!(
                s,
                "int{n} sd(int{n} b, int{n} a) {{ return int{n}({}); }}",
                list(&|c| format!("sd(b.{c}, a.{c})"))
            );
            let _ = writeln!(
                s,
                "uint{n} sd(uint{n} b, uint{n} a) {{ return uint{n}({}); }}",
                list(&|c| format!("sd(b.{c}, a.{c})"))
            );
            let _ = writeln!(s, "int{n} f2i(float{n} x) {{ return int{n}({}); }}", list(&|c| format!("f2i(x.{c})")));
            let _ = writeln!(s, "uint{n} f2u(float{n} x) {{ return uint{n}({}); }}", list(&|c| format!("f2u(x.{c})")));
        }
        if hl {
            s += "uint clz_uint(uint x) { return x == 0u ? 32u : 31u - firstbithigh(x); }\n";
            s += "int clz_int(int x) { return int(clz_uint(asuint(x))); }\n";
            s += "uint ctz_uint(uint x) { return x == 0u ? 32u : firstbitlow(x); }\n";
            s += "int ctz_int(int x) { return int(ctz_uint(asuint(x))); }\n";
            s += "uint flb_uint(uint x) { return firstbithigh(x); }\n";
            s += "int flb_int(int x) { return firstbithigh(x); }\n";
            s += "uint ftb_uint(uint x) { return firstbitlow(x); }\n";
            s += "int ftb_int(int x) { return firstbitlow(x); }\n";
        } else {
            s += "uint clz_uint(uint x) { return clz(x); }\nint clz_int(int x) { return int(clz(uint(x))); }\n";
            s += "uint ctz_uint(uint x) { return ctz(x); }\nint ctz_int(int x) { return int(ctz(uint(x))); }\n";
            s += "uint flb_uint(uint x) { return x == 0u ? 0xFFFFFFFFu : 31u - clz(x); }\n";
            s += "int flb_int(int x) { uint v = x < 0 ? ~uint(x) : uint(x); return v == 0u ? -1 : int(31u - clz(v)); }\n";
            s += "uint ftb_uint(uint x) { return x == 0u ? 0xFFFFFFFFu : ctz(x); }\n";
            s += "int ftb_int(int x) { return x == 0 ? -1 : int(ctz(uint(x))); }\n";
        }
        s += "uint extract_uint(uint e, uint o, uint c) { o = min(o, 32u); c = min(c, 32u - o); return c == 0u ? 0u : (e << (32u - o - c)) >> (32u - c); }\n";
        s += "int extract_int(int e, uint o, uint c) { o = min(o, 32u); c = min(c, 32u - o); return c == 0u ? 0 : (e << (32u - o - c)) >> (32u - c); }\n";
        s += "uint insert_uint(uint e, uint n, uint o, uint c) { o = min(o, 32u); c = min(c, 32u - o); if (c == 0u) { return e; } uint m = (c == 32u ? 0xFFFFFFFFu : ((1u << c) - 1u)) << o; return (e & ~m) | ((n << o) & m); }\n";
        s += "int insert_int(int e, int n, uint o, uint c) { return int(insert_uint(uint(e), uint(n), o, c)); }\n";
        s
    }
}
