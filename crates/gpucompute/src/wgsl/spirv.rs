//! SPIR-V 1.3 output for one compute entry point of a checked module (Vulkan 1.1 and later). Locals are Function
//! variables (the driver's compiler turns them into registers), control flow is structured with merge blocks, and
//! buffer types carry explicit layout, so values loaded from a buffer are rebuilt in plain types when they are
//! aggregates. Integer division and shifts follow WGSL: no trap on zero, shift counts are taken modulo 32.

use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use super::Error;
use super::ir::*;

type Id = u32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BindingKind {
    Uniform,
    StorageRead,
    StorageReadWrite,
}

#[derive(Clone, Debug)]
pub struct BindingInfo {
    pub group: u32,
    pub binding: u32,
    pub kind: BindingKind,
    /// Bytes the shader needs at least (the static part of the type).
    pub min_size: u64,
}

pub struct Output {
    pub words: Vec<u32>,
    pub bindings: Vec<BindingInfo>,
    pub workgroup_size: [u32; 3],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Class {
    Function,
    Private,
    Workgroup,
    Uniform,
    Storage,
}

impl Class {
    fn code(self) -> u32 {
        match self {
            Class::Function => 7,
            Class::Private => 6,
            Class::Workgroup => 4,
            Class::Uniform => 2,
            Class::Storage => 12,
        }
    }

    fn layout(self) -> bool {
        matches!(self, Class::Uniform | Class::Storage)
    }
}

#[derive(Clone)]
struct Place {
    ptr: Id,
    class: Class,
    ty: Type,
}

fn e<T>(msg: impl Into<String>) -> Result<T, Error> {
    Err(Error::new(0, msg))
}

struct GlobalInfo {
    var: Id,
    wrapped: bool,
    class: Class,
}

struct Emitter<'m> {
    stage: Stage,
    m: &'m Module,
    next: Id,
    types: Vec<u32>,
    decorations: Vec<u32>,
    names: Vec<u32>,
    type_ids: HashMap<String, Id>,
    const_ids: HashMap<String, Id>,
    ptr_ids: HashMap<(u32, Id), Id>,
    glsl: Id,
    /// per function
    body: Vec<u32>,
    label: Id,
    terminated: bool,
    locals: Vec<(Id, Id)>,
    local_ptrs: Vec<Id>,
    params: Vec<Id>,
    flow: Vec<Flow>,
    fn_ids: Vec<Id>,
    globals: HashMap<usize, GlobalInfo>,
    private_consts: HashMap<String, Id>,
    ret: Option<Type>,
}

struct Flow {
    brk: Id,
    cont: Option<Id>,
}

fn push(v: &mut Vec<u32>, op: u32, operands: &[u32]) {
    v.push(((operands.len() as u32 + 1) << 16) | op);
    v.extend_from_slice(operands);
}

fn string_words(s: &str) -> Vec<u32> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    while !b.len().is_multiple_of(4) {
        b.push(0);
    }
    b.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

pub fn emit(m: &Module, entry: usize) -> Result<Output, Error> {
    let f = &m.functions[entry];
    let Some(info) = &f.entry else { return e("not an entry point") };
    let stage = info.stage;
    let reachable = reachable_functions(m, entry);
    let used_globals = used_globals(m, &reachable);
    let mut em = Emitter {
        m,
        next: 1,
        types: Vec::new(),
        decorations: Vec::new(),
        names: Vec::new(),
        type_ids: HashMap::new(),
        const_ids: HashMap::new(),
        ptr_ids: HashMap::new(),
        glsl: 0,
        body: Vec::new(),
        label: 0,
        terminated: false,
        locals: Vec::new(),
        local_ptrs: Vec::new(),
        params: Vec::new(),
        flow: Vec::new(),
        fn_ids: Vec::new(),
        globals: HashMap::new(),
        private_consts: HashMap::new(),
        ret: None,
        stage,
    };
    em.glsl = em.id();
    em.fn_ids = (0..m.functions.len()).map(|_| 0).collect();
    for &i in &reachable {
        em.fn_ids[i] = em.id();
    }
    // Globals.
    let mut bindings = Vec::new();
    let mut sorted: Vec<usize> = used_globals.iter().copied().collect();
    sorted.sort();
    for g in sorted {
        em.global(g, &mut bindings)?;
    }
    // Functions.
    let mut fn_words = Vec::new();
    for &i in &reachable {
        em.function(i, &mut fn_words)?;
    }
    // The entry wrapper: void main() { user_entry(builtins...) }.
    let void = em.type_void();
    let fnty = em.type_function(void, &[]);
    let main = em.id();
    let mut inputs: Vec<Id> = Vec::new();
    let mut input_values = Vec::new();
    let mut body = Vec::new();
    let label = em.id();
    for &(param, which) in &info.inputs {
        let (ty, code) = match which {
            BuiltinInput::LocalInvocationId => (Type::Vector(3, Scalar::U32), 27),
            BuiltinInput::GlobalInvocationId => (Type::Vector(3, Scalar::U32), 28),
            BuiltinInput::WorkgroupId => (Type::Vector(3, Scalar::U32), 26),
            BuiltinInput::NumWorkgroups => (Type::Vector(3, Scalar::U32), 24),
            BuiltinInput::LocalInvocationIndex => (Type::U32, 29),
        };
        let t = em.ty(&ty, false)?;
        let p = em.ptr(1, t);
        let var = em.id();
        push(&mut em.types, 59, &[p, var, 1]);
        push(&mut em.decorations, 71, &[var, 11, code]);
        inputs.push(var);
        input_values.push((param, var, t));
    }
    let mut args = vec![0; f.params.len()];
    for (param, var, t) in input_values {
        let v = em.id();
        push(&mut body, 61, &[t, v, var]);
        args[param] = v;
    }
    // Graphics stages: load each input variable, rebuild struct parameters, and spread the result over outputs.
    for (i, ios) in info.args.iter().enumerate() {
        let ty = f.params[i].clone();
        let members: Vec<Type> = match &ty {
            Type::Struct(s) => m.structs[*s].members.iter().map(|x| x.ty.clone()).collect(),
            other => vec![other.clone()],
        };
        let mut parts = Vec::new();
        for (member, &io) in members.iter().zip(ios) {
            let (var, t) = em.stage_variable(member, io, 1)?;
            inputs.push(var);
            let v = em.id();
            push(&mut body, 61, &[t, v, var]);
            parts.push(v);
        }
        args[i] = if matches!(ty, Type::Struct(_)) {
            let t = em.ty(&ty, false)?;
            let v = em.id();
            let mut ops = vec![t, v];
            ops.extend(&parts);
            push(&mut body, 80, &ops);
            v
        } else {
            parts[0]
        };
    }
    let rt = match &f.ret {
        Some(t) => em.ty(t, false)?,
        None => void,
    };
    let call = em.id();
    let mut ops = vec![rt, call, em.fn_ids[entry]];
    ops.extend(args);
    push(&mut body, 57, &ops);
    if let Some(ret) = &f.ret {
        match ret {
            Type::Struct(s) => {
                for (k, (member, &io)) in m.structs[*s].members.iter().zip(&info.outputs).enumerate() {
                    let (var, t) = em.stage_variable(&member.ty, io, 3)?;
                    inputs.push(var);
                    let v = em.id();
                    push(&mut body, 81, &[t, v, call, k as u32]);
                    push(&mut body, 62, &[var, v]);
                }
            }
            other => {
                let (var, _) = em.stage_variable(other, info.outputs[0], 3)?;
                inputs.push(var);
                push(&mut body, 62, &[var, call]);
            }
        }
    }
    push(&mut body, 253, &[]);
    let mut main_fn = Vec::new();
    push(&mut main_fn, 54, &[void, main, 0, fnty]);
    push(&mut main_fn, 248, &[label]);
    main_fn.extend(body);
    push(&mut main_fn, 56, &[]);
    // Assemble.
    let mut out = vec![0x0723_0203, 0x0001_0300, 0, 0, 0];
    push(&mut out, 17, &[1]);
    let mut imp = vec![em.glsl];
    imp.extend(string_words("GLSL.std.450"));
    push(&mut out, 11, &imp);
    push(&mut out, 14, &[0, 1]);
    let model = match stage {
        Stage::Compute => 5,
        Stage::Vertex => 0,
        Stage::Fragment => 4,
    };
    let mut ep = vec![model, main];
    ep.extend(string_words("main"));
    ep.extend(&inputs);
    push(&mut out, 15, &ep);
    let ws = info.workgroup_size;
    match stage {
        Stage::Compute => push(&mut out, 16, &[main, 17, ws[0], ws[1], ws[2]]),
        // OriginUpperLeft.
        Stage::Fragment => push(&mut out, 16, &[main, 7]),
        Stage::Vertex => {}
    }
    out.extend(&em.names);
    out.extend(&em.decorations);
    out.extend(&em.types);
    out.extend(&fn_words);
    out.extend(&main_fn);
    out[3] = em.next;
    Ok(Output { words: out, bindings, workgroup_size: ws })
}

pub(super) fn reachable_functions(m: &Module, entry: usize) -> Vec<usize> {
    let mut seen = vec![entry];
    let mut i = 0;
    while i < seen.len() {
        let mut calls = Vec::new();
        for s in &m.functions[seen[i]].body {
            stmt_calls(s, &mut calls);
        }
        for c in calls {
            if !seen.contains(&c) {
                seen.push(c);
            }
        }
        i += 1;
    }
    // Callees first is not required by SPIR-V, but a stable order keeps output reproducible.
    seen.sort();
    seen
}

fn stmt_calls(s: &Stmt, out: &mut Vec<usize>) {
    walk_stmt(s, &mut |e| {
        if let ExprKind::Call(f, _) = &e.kind {
            out.push(*f);
        }
    });
}

pub(super) fn used_globals(m: &Module, fns: &[usize]) -> HashSet<usize> {
    let mut out = HashSet::new();
    for &f in fns {
        for s in &m.functions[f].body {
            walk_stmt(s, &mut |e| {
                if let ExprKind::Global(g) = &e.kind {
                    out.insert(*g);
                }
            });
        }
    }
    out
}

fn walk_stmt(s: &Stmt, f: &mut dyn FnMut(&Expr)) {
    match s {
        Stmt::Init(_, v) => walk_expr(v, f),
        Stmt::Assign(a, b) => {
            walk_expr(a, f);
            walk_expr(b, f);
        }
        Stmt::If(c, a, b) => {
            walk_expr(c, f);
            a.iter().chain(b).for_each(|s| walk_stmt(s, f));
        }
        Stmt::Loop(a, b, c) => {
            a.iter().chain(b).for_each(|s| walk_stmt(s, f));
            if let Some(c) = c {
                walk_expr(c, f);
            }
        }
        Stmt::Switch(v, cases) => {
            walk_expr(v, f);
            cases.iter().flat_map(|c| c.1.iter()).for_each(|s| walk_stmt(s, f));
        }
        Stmt::Return(Some(v)) | Stmt::Expr(v) => walk_expr(v, f),
        Stmt::Block(b) => b.iter().for_each(|s| walk_stmt(s, f)),
        _ => {}
    }
}

fn walk_expr(x: &Expr, f: &mut dyn FnMut(&Expr)) {
    f(x);
    match &x.kind {
        ExprKind::Unary(_, a)
        | ExprKind::Convert(a)
        | ExprKind::Bitcast(a)
        | ExprKind::Member(a, _)
        | ExprKind::Swizzle(a, _) => walk_expr(a, f),
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
            walk_expr(a, f);
            walk_expr(b, f);
        }
        ExprKind::Call(_, v) | ExprKind::Builtin(_, v) | ExprKind::Construct(v) => {
            v.iter().for_each(|a| walk_expr(a, f))
        }
        _ => {}
    }
}

impl<'m> Emitter<'m> {
    fn id(&mut self) -> Id {
        let i = self.next;
        self.next += 1;
        i
    }

    fn op(&mut self, op: u32, operands: &[u32]) {
        push(&mut self.body, op, operands);
    }

    /// An instruction with a result: returns its id.
    fn res(&mut self, op: u32, ty: Id, operands: &[u32]) -> Id {
        let r = self.id();
        let mut v = vec![ty, r];
        v.extend_from_slice(operands);
        push(&mut self.body, op, &v);
        r
    }

    /// ---- types and constants ----
    fn type_void(&mut self) -> Id {
        if let Some(&i) = self.type_ids.get("void") {
            return i;
        }
        let i = self.id();
        push(&mut self.types, 19, &[i]);
        self.type_ids.insert("void".into(), i);
        i
    }

    fn type_function(&mut self, ret: Id, params: &[Id]) -> Id {
        let key = format!("fn{ret}:{params:?}");
        if let Some(&i) = self.type_ids.get(&key) {
            return i;
        }
        let i = self.id();
        let mut ops = vec![i, ret];
        ops.extend_from_slice(params);
        push(&mut self.types, 33, &ops);
        self.type_ids.insert(key, i);
        i
    }

    fn scalar(&mut self, s: Scalar) -> Id {
        let key = format!("{s:?}");
        if let Some(&i) = self.type_ids.get(&key) {
            return i;
        }
        let i = self.id();
        match s {
            Scalar::Bool => push(&mut self.types, 20, &[i]),
            Scalar::I32 => push(&mut self.types, 21, &[i, 32, 1]),
            Scalar::U32 => push(&mut self.types, 21, &[i, 32, 0]),
            Scalar::F32 => push(&mut self.types, 22, &[i, 32]),
        }
        self.type_ids.insert(key, i);
        i
    }

    /// The SPIR-V type; `layout` adds Offset and ArrayStride decorations for buffer memory.
    fn ty(&mut self, t: &Type, layout: bool) -> Result<Id, Error> {
        let key = format!("{t:?}/{layout}");
        if let Some(&i) = self.type_ids.get(&key) {
            return Ok(i);
        }
        let id = match t {
            Type::Scalar(s) | Type::Atomic(s) => self.scalar(*s),
            Type::AbstractInt | Type::AbstractFloat => return e("an abstract number reached code generation"),
            Type::Vector(n, s) => {
                let c = self.scalar(*s);
                let i = self.id();
                push(&mut self.types, 23, &[i, c, *n as u32]);
                i
            }
            Type::Array(el, len) => {
                let elem = self.ty(el, layout)?;
                let stride = self.m.stride_of(el);
                let i = self.id();
                match len {
                    Some(n) => {
                        let l = self.const_u32(*n);
                        push(&mut self.types, 28, &[i, elem, l]);
                    }
                    None => push(&mut self.types, 29, &[i, elem]),
                }
                if layout {
                    push(&mut self.decorations, 71, &[i, 6, stride]);
                }
                i
            }
            Type::Struct(si) => {
                let def = self.m.structs[*si].clone();
                let mut members = Vec::new();
                for mem in &def.members {
                    members.push(self.ty(&mem.ty, layout)?);
                }
                let i = self.id();
                let mut ops = vec![i];
                ops.extend(&members);
                push(&mut self.types, 30, &ops);
                if layout {
                    for (k, mem) in def.members.iter().enumerate() {
                        push(&mut self.decorations, 72, &[i, k as u32, 35, mem.offset]);
                    }
                }
                i
            }
        };
        self.type_ids.insert(key, id);
        Ok(id)
    }

    fn ptr(&mut self, class: u32, pointee: Id) -> Id {
        if let Some(&i) = self.ptr_ids.get(&(class, pointee)) {
            return i;
        }
        let i = self.id();
        push(&mut self.types, 32, &[i, class, pointee]);
        self.ptr_ids.insert((class, pointee), i);
        i
    }

    fn const_u32(&mut self, v: u32) -> Id {
        let key = format!("u{v}");
        if let Some(&i) = self.const_ids.get(&key) {
            return i;
        }
        let t = self.scalar(Scalar::U32);
        let i = self.id();
        push(&mut self.types, 43, &[t, i, v]);
        self.const_ids.insert(key, i);
        i
    }

    fn const_of(&mut self, ty: &Type, c: &Const) -> Result<Id, Error> {
        let key = format!("{ty:?}={c:?}");
        if let Some(&i) = self.const_ids.get(&key) {
            return Ok(i);
        }
        let t = self.ty(ty, false)?;
        let id = match (ty, c) {
            (Type::Scalar(Scalar::Bool), Const::Bool(b)) => {
                let i = self.id();
                push(&mut self.types, if *b { 41 } else { 42 }, &[t, i]);
                i
            }
            (Type::Scalar(Scalar::I32), Const::I32(v)) => self.lit_const(t, *v as u32),
            (Type::Scalar(Scalar::U32), Const::U32(v)) => self.lit_const(t, *v),
            (Type::Scalar(Scalar::F32), Const::F32(v)) => self.lit_const(t, v.to_bits()),
            (Type::Atomic(s), c) => return self.const_of(&Type::Scalar(*s), c),
            (Type::Vector(_, s), Const::Composite(parts)) => {
                let mut ids = Vec::new();
                for p in parts {
                    ids.push(self.const_of(&Type::Scalar(*s), p)?);
                }
                self.composite_const(t, &ids)
            }
            (Type::Array(el, _), Const::Composite(parts)) => {
                let mut ids = Vec::new();
                for p in parts {
                    ids.push(self.const_of(el, p)?);
                }
                self.composite_const(t, &ids)
            }
            (Type::Struct(si), Const::Composite(parts)) => {
                let tys: Vec<Type> = self.m.structs[*si].members.iter().map(|m| m.ty.clone()).collect();
                let mut ids = Vec::new();
                for (p, mt) in parts.iter().zip(&tys) {
                    ids.push(self.const_of(mt, p)?);
                }
                self.composite_const(t, &ids)
            }
            _ => return e(format!("constant {c:?} does not fit {ty:?}")),
        };
        self.const_ids.insert(key, id);
        Ok(id)
    }

    fn lit_const(&mut self, t: Id, bits: u32) -> Id {
        let i = self.id();
        push(&mut self.types, 43, &[t, i, bits]);
        i
    }

    fn composite_const(&mut self, t: Id, parts: &[Id]) -> Id {
        let i = self.id();
        let mut ops = vec![t, i];
        ops.extend_from_slice(parts);
        push(&mut self.types, 44, &ops);
        i
    }

    /// ---- globals ----
    fn global(&mut self, gi: usize, bindings: &mut Vec<BindingInfo>) -> Result<(), Error> {
        let g = self.m.globals[gi].clone();
        let (class, layout) = match g.space {
            Space::Private => (Class::Private, false),
            Space::Workgroup => (Class::Workgroup, false),
            Space::Uniform => (Class::Uniform, true),
            Space::StorageRead | Space::StorageReadWrite => (Class::Storage, true),
        };
        let mut wrapped = false;
        let var_ty = if layout {
            // Buffers are Block structs: a struct with a trailing runtime array is one already; others get wrapped.
            match &g.ty {
                Type::Struct(_) => self.ty(&g.ty, true)?,
                other => {
                    wrapped = true;
                    let inner = self.ty(other, true)?;
                    let i = self.id();
                    push(&mut self.types, 30, &[i, inner]);
                    push(&mut self.decorations, 72, &[i, 0, 35, 0]);
                    i
                }
            }
        } else {
            self.ty(&g.ty, false)?
        };
        if layout {
            if g.space == Space::Uniform {
                self.check_uniform_layout(&g.ty)?;
            }
            // A struct used as a buffer needs the Block decoration once; a struct type is only a Block if it
            // is used as a buffer, which the layout flavour of the type guarantees.
            let key = format!("block{var_ty}");
            if self.type_ids.insert(key, 1).is_none() {
                push(&mut self.decorations, 71, &[var_ty, 2]);
            }
        }
        let p = self.ptr(class.code(), var_ty);
        let var = self.id();
        match (&g.init, class) {
            (Some(c), Class::Private) => {
                let init = self.const_of(&g.ty, c)?;
                push(&mut self.types, 59, &[p, var, class.code(), init]);
            }
            _ => push(&mut self.types, 59, &[p, var, class.code()]),
        }
        if let Some((set, binding)) = g.binding {
            push(&mut self.decorations, 71, &[var, 34, set]);
            push(&mut self.decorations, 71, &[var, 33, binding]);
            if g.space == Space::StorageRead {
                push(&mut self.decorations, 71, &[var, 24]);
            }
            let kind = match g.space {
                Space::Uniform => BindingKind::Uniform,
                Space::StorageRead => BindingKind::StorageRead,
                _ => BindingKind::StorageReadWrite,
            };
            let min = match &g.ty {
                Type::Array(el, None) => self.m.stride_of(el) as u64,
                Type::Struct(si) => {
                    let st = &self.m.structs[*si];
                    match st.members.last().map(|m| &m.ty) {
                        Some(Type::Array(el, None)) => {
                            st.members.last().unwrap().offset as u64 + self.m.stride_of(el) as u64
                        }
                        _ => st.size as u64,
                    }
                }
                other => self.m.size_of(other) as u64,
            };
            bindings.push(BindingInfo { group: set, binding, kind, min_size: min });
        }
        self.globals.insert(gi, GlobalInfo { var, wrapped, class });
        Ok(())
    }

    fn check_uniform_layout(&self, t: &Type) -> Result<(), Error> {
        match t {
            Type::Array(el, _) => {
                if !self.m.stride_of(el).is_multiple_of(16) {
                    return e("array elements in a uniform buffer need a stride that is a multiple of 16 bytes");
                }
                self.check_uniform_layout(el)
            }
            Type::Struct(si) => {
                for m in &self.m.structs[*si].members {
                    self.check_uniform_layout(&m.ty)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// A module-level Input (class 1) or Output (class 3) variable with its decoration; returns it and its type.
    fn stage_variable(&mut self, ty: &Type, io: Io, class: u32) -> Result<(Id, Id), Error> {
        let t = self.ty(ty, false)?;
        let p = self.ptr(class, t);
        let var = self.id();
        push(&mut self.types, 59, &[p, var, class]);
        match io {
            Io::Location(n) => {
                push(&mut self.decorations, 71, &[var, 30, n]);
                // Integers cannot be interpolated.
                if class == 1 && self.stage == Stage::Fragment && !matches!(ty.scalar(), Some(Scalar::F32)) {
                    push(&mut self.decorations, 71, &[var, 14]);
                }
            }
            Io::Position => {
                let code = if class == 1 { 15 } else { 0 };
                push(&mut self.decorations, 71, &[var, 11, code]);
            }
            Io::VertexIndex => push(&mut self.decorations, 71, &[var, 11, 42]),
            Io::InstanceIndex => push(&mut self.decorations, 71, &[var, 11, 43]),
        }
        Ok((var, t))
    }

    /// ---- functions ----
    fn function(&mut self, fi: usize, out: &mut Vec<u32>) -> Result<(), Error> {
        let f = self.m.functions[fi].clone();
        self.body = Vec::new();
        self.terminated = false;
        self.locals.clear();
        self.local_ptrs.clear();
        self.params.clear();
        self.flow.clear();
        self.ret = f.ret.clone();
        let ret_ty = match &f.ret {
            Some(t) => self.ty(t, false)?,
            None => self.type_void(),
        };
        let mut ptys = Vec::new();
        for p in &f.params {
            ptys.push(self.ty(p, false)?);
        }
        let fty = self.type_function(ret_ty, &ptys);
        let fid = self.fn_ids[fi];
        let mut head = Vec::new();
        push(&mut head, 54, &[ret_ty, fid, 0, fty]);
        for &t in &ptys {
            let p = self.id();
            push(&mut head, 55, &[t, p]);
            self.params.push(p);
        }
        // Locals, all declared up front (they must open the first block).
        for l in &f.locals {
            let t = self.ty(&l.ty, false)?;
            let p = self.ptr(7, t);
            let v = self.id();
            self.locals.push((v, p));
            self.local_ptrs.push(v);
        }
        self.label = self.id();
        let entry = self.label;
        for s in &f.body {
            self.stmt(s)?;
        }
        if !self.terminated {
            if f.ret.is_none() {
                self.op(253, &[]);
            } else {
                self.op(255, &[]);
            }
        }
        out.extend(head);
        push(out, 248, &[entry]);
        for (i, l) in f.locals.iter().enumerate() {
            let t = self.ty(&l.ty, false)?;
            let _ = t;
            let (v, p) = self.locals[i];
            push(out, 59, &[p, v, 7]);
        }
        out.extend(std::mem::take(&mut self.body));
        push(out, 56, &[]);
        Ok(())
    }

    fn start(&mut self, label: Id) {
        self.op(248, &[label]);
        self.label = label;
        self.terminated = false;
    }

    fn branch(&mut self, target: Id) {
        if !self.terminated {
            self.op(249, &[target]);
            self.terminated = true;
        }
    }

    fn stmt(&mut self, s: &Stmt) -> Result<(), Error> {
        if self.terminated {
            // Code after a return, break or continue is unreachable; SPIR-V has no place for it.
            return Ok(());
        }
        match s {
            Stmt::Init(local, v) => {
                let val = self.value(v)?;
                let ptr = self.local_ptrs[*local];
                self.op(62, &[ptr, val]);
            }
            Stmt::Assign(target, v) => {
                let val = self.value(v)?;
                let place = self.place(target)?.ok_or_else(|| Error::new(0, "assignment target is not a variable"))?;
                self.store(&place, val)?;
            }
            Stmt::Expr(x) => {
                self.value(x)?;
            }
            Stmt::Block(b) => {
                for s in b {
                    self.stmt(s)?;
                }
            }
            Stmt::If(c, then, els) => {
                let cv = self.value(c)?;
                let (t, m) = (self.id(), self.id());
                let el = if els.is_empty() { m } else { self.id() };
                self.op(247, &[m, 0]);
                self.op(250, &[cv, t, el]);
                self.terminated = true;
                self.start(t);
                for s in then {
                    self.stmt(s)?;
                }
                let then_done = self.terminated;
                self.branch(m);
                let mut else_done = false;
                if !els.is_empty() {
                    self.start(el);
                    for s in els {
                        self.stmt(s)?;
                    }
                    else_done = self.terminated;
                    self.branch(m);
                }
                self.start(m);
                if then_done && else_done {
                    self.op(255, &[]);
                    self.terminated = true;
                }
            }
            Stmt::Loop(body, cont, break_if) => {
                let (header, bodyl, contl, merge) = (self.id(), self.id(), self.id(), self.id());
                self.branch(header);
                self.start(header);
                self.op(246, &[merge, contl, 0]);
                self.op(249, &[bodyl]);
                self.terminated = true;
                self.start(bodyl);
                self.flow.push(Flow { brk: merge, cont: Some(contl) });
                for s in body {
                    self.stmt(s)?;
                }
                self.branch(contl);
                self.start(contl);
                for s in cont {
                    self.stmt(s)?;
                }
                if !self.terminated {
                    match break_if {
                        Some(c) => {
                            let cv = self.value(c)?;
                            self.op(250, &[cv, merge, header]);
                            self.terminated = true;
                        }
                        None => self.branch(header),
                    }
                }
                self.flow.pop();
                self.start(merge);
            }
            Stmt::Switch(v, cases) => {
                let sel = self.value(v)?;
                let merge = self.id();
                let labels: Vec<Id> = cases.iter().map(|_| self.id()).collect();
                let default = cases.iter().position(|c| c.0.contains(&None)).map(|i| labels[i]).unwrap_or(merge);
                self.op(247, &[merge, 0]);
                let mut ops = vec![sel, default];
                let mut seen = HashSet::new();
                for (i, c) in cases.iter().enumerate() {
                    for s in c.0.iter().flatten() {
                        if seen.insert(*s) {
                            ops.push(*s as u32);
                            ops.push(labels[i]);
                        }
                    }
                }
                self.op(251, &ops);
                self.terminated = true;
                self.flow.push(Flow { brk: merge, cont: None });
                for (i, c) in cases.iter().enumerate() {
                    self.start(labels[i]);
                    for s in &c.1 {
                        self.stmt(s)?;
                    }
                    self.branch(merge);
                }
                self.flow.pop();
                self.start(merge);
            }
            Stmt::Break => {
                let t = self.flow.last().ok_or_else(|| Error::new(0, "break outside a loop"))?.brk;
                self.branch(t);
            }
            Stmt::Continue => {
                let t = self
                    .flow
                    .iter()
                    .rev()
                    .find_map(|f| f.cont)
                    .ok_or_else(|| Error::new(0, "continue outside a loop"))?;
                self.branch(t);
            }
            Stmt::Return(v) => {
                match v {
                    Some(x) => {
                        let val = self.value(x)?;
                        self.op(254, &[val]);
                    }
                    None => self.op(253, &[]),
                }
                self.terminated = true;
            }
            Stmt::Discard => {
                if self.stage != Stage::Fragment {
                    return e("discard is only available in fragment shaders");
                }
                self.op(252, &[]);
                self.terminated = true;
            }
        }
        Ok(())
    }

    /// ---- places (pointers) ----
    fn is_place(&self, x: &Expr) -> bool {
        match &x.kind {
            ExprKind::Local(_) | ExprKind::Global(_) => true,
            ExprKind::Member(b, _) => self.is_place(b),
            ExprKind::Index(b, _) => self.is_place(b),
            ExprKind::Swizzle(b, l) => l.len() == 1 && self.is_place(b),
            _ => false,
        }
    }

    fn place(&mut self, x: &Expr) -> Result<Option<Place>, Error> {
        Ok(match &x.kind {
            ExprKind::Local(i) => Some(Place { ptr: self.local_ptrs[*i], class: Class::Function, ty: x.ty.clone() }),
            ExprKind::Global(g) => {
                let (var, wrapped, class) = {
                    let gi = self.globals.get(g).ok_or_else(|| Error::new(0, "a global was not declared"))?;
                    (gi.var, gi.wrapped, gi.class)
                };
                if wrapped {
                    let zero = self.const_u32(0);
                    let inner = self.ty(&x.ty, class.layout())?;
                    let pt = self.ptr(class.code(), inner);
                    let p = self.res(65, pt, &[var, zero]);
                    Some(Place { ptr: p, class, ty: x.ty.clone() })
                } else {
                    Some(Place { ptr: var, class, ty: x.ty.clone() })
                }
            }
            ExprKind::Member(b, k) => {
                let Some(base) = self.place(b)? else { return Ok(None) };
                let idx = self.const_u32(*k);
                let t = self.ty(&x.ty, base.class.layout())?;
                let pt = self.ptr(base.class.code(), t);
                let p = self.res(65, pt, &[base.ptr, idx]);
                Some(Place { ptr: p, class: base.class, ty: x.ty.clone() })
            }
            ExprKind::Index(b, i) => {
                let Some(base) = self.place(b)? else { return Ok(None) };
                let idx = self.index_value(i, &b.ty)?;
                let t = self.ty(&x.ty, base.class.layout())?;
                let pt = self.ptr(base.class.code(), t);
                let p = self.res(65, pt, &[base.ptr, idx]);
                Some(Place { ptr: p, class: base.class, ty: x.ty.clone() })
            }
            ExprKind::Swizzle(b, lanes) if lanes.len() == 1 => {
                let Some(base) = self.place(b)? else { return Ok(None) };
                let idx = self.const_u32(lanes[0] as u32);
                let t = self.ty(&x.ty, base.class.layout())?;
                let pt = self.ptr(base.class.code(), t);
                let p = self.res(65, pt, &[base.ptr, idx]);
                Some(Place { ptr: p, class: base.class, ty: x.ty.clone() })
            }
            _ => None,
        })
    }

    /// An index operand: constants stay as they are, dynamic indices into fixed arrays are clamped.
    fn index_value(&mut self, i: &Expr, base: &Type) -> Result<Id, Error> {
        let v = self.value(i)?;
        let len = match base {
            Type::Array(_, Some(n)) => Some(*n),
            Type::Vector(n, _) => Some(*n as u32),
            _ => None,
        };
        if let (Some(n), false) = (len, matches!(i.kind, ExprKind::Const(_))) {
            let u = self.scalar(Scalar::U32);
            let as_u = if i.ty == Type::I32 { self.res(124, u, &[v]) } else { v };
            let max = self.const_u32(n - 1);
            return Ok(self.ext(u, 38, &[as_u, max]));
        }
        Ok(v)
    }

    fn ext(&mut self, ty: Id, inst: u32, args: &[Id]) -> Id {
        let mut ops = vec![self.glsl, inst];
        ops.extend_from_slice(args);
        self.res(12, ty, &ops)
    }

    fn load(&mut self, p: &Place) -> Result<Id, Error> {
        let plain = self.ty(&p.ty, false)?;
        if !p.class.layout() || matches!(p.ty, Type::Scalar(_) | Type::Vector(..) | Type::Atomic(_)) {
            let ty = if p.class.layout() { self.ty(&p.ty, true)? } else { plain };
            return Ok(self.res(61, ty, &[p.ptr]));
        }
        // An aggregate from buffer memory: rebuild it member by member in plain types.
        match &p.ty {
            Type::Struct(si) => {
                let members: Vec<Type> = self.m.structs[*si].members.iter().map(|m| m.ty.clone()).collect();
                let mut parts = Vec::new();
                for (k, mt) in members.iter().enumerate() {
                    let idx = self.const_u32(k as u32);
                    let t = self.ty(mt, true)?;
                    let pt = self.ptr(p.class.code(), t);
                    let ptr = self.res(65, pt, &[p.ptr, idx]);
                    parts.push(self.load(&Place { ptr, class: p.class, ty: mt.clone() })?);
                }
                Ok(self.res(80, plain, &parts))
            }
            Type::Array(el, Some(n)) if *n <= 256 => {
                let mut parts = Vec::new();
                for k in 0..*n {
                    let idx = self.const_u32(k);
                    let t = self.ty(el, true)?;
                    let pt = self.ptr(p.class.code(), t);
                    let ptr = self.res(65, pt, &[p.ptr, idx]);
                    parts.push(self.load(&Place { ptr, class: p.class, ty: (**el).clone() })?);
                }
                Ok(self.res(80, plain, &parts))
            }
            _ => e("this aggregate cannot be read from a buffer as a whole"),
        }
    }

    fn store(&mut self, p: &Place, v: Id) -> Result<(), Error> {
        if p.class.layout() && !matches!(p.ty, Type::Scalar(_) | Type::Vector(..) | Type::Atomic(_)) {
            return e("a whole struct or array cannot be stored to a buffer; assign its elements");
        }
        self.op(62, &[p.ptr, v]);
        Ok(())
    }

    /// ---- values ----
    fn value(&mut self, x: &Expr) -> Result<Id, Error> {
        match &x.kind {
            ExprKind::Const(c) => self.const_of(&x.ty, c),
            ExprKind::Param(i) => Ok(self.params[*i]),
            ExprKind::Local(_) | ExprKind::Global(_) => {
                let p = self.place(x)?.unwrap();
                self.load(&p)
            }
            ExprKind::Member(b, k) => {
                if self.is_place(x) {
                    let p = self.place(x)?.unwrap();
                    return self.load(&p);
                }
                let base = self.value(b)?;
                let t = self.ty(&x.ty, false)?;
                Ok(self.res(81, t, &[base, *k]))
            }
            ExprKind::Index(b, i) => {
                if self.is_place(x) {
                    let p = self.place(x)?.unwrap();
                    return self.load(&p);
                }
                self.index_of_value(x, b, i)
            }
            ExprKind::Swizzle(b, lanes) => {
                if lanes.len() == 1 && self.is_place(x) {
                    let p = self.place(x)?.unwrap();
                    return self.load(&p);
                }
                let base = self.value(b)?;
                let t = self.ty(&x.ty, false)?;
                if lanes.len() == 1 {
                    return Ok(self.res(81, t, &[base, lanes[0] as u32]));
                }
                let mut ops = vec![base, base];
                ops.extend(lanes.iter().map(|&l| l as u32));
                Ok(self.res(79, t, &ops))
            }
            ExprKind::Unary(op, a) => {
                let v = self.value(a)?;
                let t = self.ty(&x.ty, false)?;
                Ok(match (op, x.ty.scalar()) {
                    (UnOp::Neg, Some(Scalar::F32)) => self.res(127, t, &[v]),
                    (UnOp::Neg, _) => self.res(126, t, &[v]),
                    (UnOp::Not, _) => self.res(168, t, &[v]),
                    (UnOp::BitNot, _) => self.res(200, t, &[v]),
                })
            }
            ExprKind::Binary(op, a, b) => self.binary(x, *op, a, b),
            ExprKind::Call(f, args) => {
                let mut ops = Vec::new();
                for a in args {
                    ops.push(self.value(a)?);
                }
                let rt = match &self.m.functions[*f].ret {
                    Some(t) => self.ty(t, false)?,
                    None => self.type_void(),
                };
                let mut v = vec![self.fn_ids[*f]];
                v.extend(ops);
                Ok(self.res(57, rt, &v))
            }
            ExprKind::Construct(parts) => {
                let t = self.ty(&x.ty, false)?;
                let mut ids = Vec::new();
                for p in parts {
                    ids.push(self.value(p)?);
                }
                if let Type::Vector(n, _) = &x.ty
                    && ids.len() == 1
                    && parts[0].ty.lanes() == 1
                {
                    ids = vec![ids[0]; *n as usize];
                }
                Ok(self.res(80, t, &ids))
            }
            ExprKind::Convert(a) => self.convert(x, a),
            ExprKind::Bitcast(a) => {
                let v = self.value(a)?;
                let t = self.ty(&x.ty, false)?;
                Ok(self.res(124, t, &[v]))
            }
            ExprKind::Builtin(b, args) => self.builtin(x, *b, args),
        }
    }

    fn index_of_value(&mut self, x: &Expr, b: &Expr, i: &Expr) -> Result<Id, Error> {
        let t = self.ty(&x.ty, false)?;
        if let Type::Vector(..) = b.ty {
            let base = self.value(b)?;
            let idx = self.value(i)?;
            return Ok(self.res(77, t, &[base, idx]));
        }
        if let ExprKind::Const(c) = &i.kind {
            let n = match c {
                Const::U32(n) => Some(*n),
                Const::I32(n) if *n >= 0 => Some(*n as u32),
                _ => None,
            };
            if let Some(n) = n {
                let base = self.value(b)?;
                return Ok(self.res(81, t, &[base, n]));
            }
        }
        // A dynamic index into a value (a constant table, a parameter): spill it to a variable first.
        let base_ty = self.ty(&b.ty, false)?;
        let ptr = if let ExprKind::Const(c) = &b.kind {
            let key = format!("{:?}={c:?}", b.ty);
            match self.private_consts.get(&key) {
                Some(&p) => p,
                None => {
                    let init = self.const_of(&b.ty, c)?;
                    let pt = self.ptr(6, base_ty);
                    let var = self.id();
                    push(&mut self.types, 59, &[pt, var, 6, init]);
                    self.private_consts.insert(key, var);
                    var
                }
            }
        } else {
            let pt = self.ptr(7, base_ty);
            let var = self.id();
            self.locals.push((var, pt));
            self.local_ptrs.push(var);
            let v = self.value(b)?;
            self.op(62, &[var, v]);
            var
        };
        let idx = self.index_value(i, &b.ty)?;
        let class = if matches!(b.kind, ExprKind::Const(_)) { 6 } else { 7 };
        let pt = self.ptr(class, t);
        let p = self.res(65, pt, &[ptr, idx]);
        Ok(self.res(61, t, &[p]))
    }

    fn splat(&mut self, v: Id, ty: &Type) -> Result<Id, Error> {
        let t = self.ty(ty, false)?;
        let n = ty.lanes() as usize;
        Ok(self.res(80, t, &vec![v; n]))
    }

    fn binary(&mut self, x: &Expr, op: BinOp, a: &Expr, b: &Expr) -> Result<Id, Error> {
        use BinOp::*;
        if matches!(op, LAnd | LOr) {
            let l = self.value(a)?;
            let (rhs, merge) = (self.id(), self.id());
            let lhs_label = self.label;
            self.op(247, &[merge, 0]);
            if op == LAnd {
                self.op(250, &[l, rhs, merge]);
            } else {
                self.op(250, &[l, merge, rhs]);
            }
            self.terminated = true;
            self.start(rhs);
            let r = self.value(b)?;
            let rhs_end = self.label;
            self.branch(merge);
            self.start(merge);
            let bt = self.scalar(Scalar::Bool);
            let short = self.const_of(&Type::BOOL, &Const::Bool(op == LOr))?;
            return Ok(self.res(245, bt, &[short, lhs_label, r, rhs_end]));
        }
        let mut l = self.value(a)?;
        let mut r = self.value(b)?;
        let operand_ty = if a.ty.lanes() >= b.ty.lanes() { a.ty.clone() } else { b.ty.clone() };
        let shift = matches!(op, Shl | Shr);
        // One side scalar against a vector: widen it (a shift's count follows the value's width too).
        if a.ty.lanes() < operand_ty.lanes() {
            l = self.splat(l, &operand_ty)?;
        }
        if b.ty.lanes() < operand_ty.lanes() {
            let rt = if shift { operand_ty.with_scalar(Scalar::U32) } else { operand_ty.clone() };
            r = self.splat(r, &rt)?;
        }
        let t = self.ty(&x.ty, false)?;
        let sc = operand_ty.scalar().unwrap_or(Scalar::F32);
        let float = sc == Scalar::F32;
        let signed = sc == Scalar::I32;
        let cmp_ty = &operand_ty;
        let _ = cmp_ty;
        Ok(match op {
            Add => self.res(if float { 129 } else { 128 }, t, &[l, r]),
            Sub => self.res(if float { 131 } else { 130 }, t, &[l, r]),
            Mul => self.res(if float { 133 } else { 132 }, t, &[l, r]),
            Div if float => self.res(136, t, &[l, r]),
            Rem if float => self.res(140, t, &[l, r]),
            Div | Rem => {
                let den = self.safe_divisor(l, r, &operand_ty, b)?;
                let code = match (op, signed) {
                    (Div, true) => 135,
                    (Div, false) => 134,
                    (_, true) => 138,
                    (_, false) => 137,
                };
                self.res(code, t, &[l, den])
            }
            And if sc == Scalar::Bool => self.res(167, t, &[l, r]),
            Or if sc == Scalar::Bool => self.res(166, t, &[l, r]),
            Xor if sc == Scalar::Bool => self.res(165, t, &[l, r]),
            And => self.res(199, t, &[l, r]),
            Or => self.res(197, t, &[l, r]),
            Xor => self.res(198, t, &[l, r]),
            Shl | Shr => {
                let mask =
                    self.const_of(&operand_ty.with_scalar(Scalar::U32), &splat_const(31u32, operand_ty.lanes()))?;
                let ut = self.ty_cache_u(&operand_ty)?;
                let count = self.res(199, ut, &[r, mask]);
                self.res(
                    if op == Shl {
                        196
                    } else if signed {
                        195
                    } else {
                        194
                    },
                    t,
                    &[l, count],
                )
            }
            Eq | Ne | Lt | Le | Gt | Ge => {
                let code = if sc == Scalar::Bool {
                    match op {
                        Eq => 164,
                        Ne => 165,
                        _ => return e("ordering of bools"),
                    }
                } else if float {
                    match op {
                        Eq => 180,
                        Ne => 183,
                        Lt => 184,
                        Le => 188,
                        Gt => 186,
                        _ => 190,
                    }
                } else if signed {
                    match op {
                        Eq => 170,
                        Ne => 171,
                        Lt => 177,
                        Le => 179,
                        Gt => 173,
                        _ => 175,
                    }
                } else {
                    match op {
                        Eq => 170,
                        Ne => 171,
                        Lt => 176,
                        Le => 178,
                        Gt => 172,
                        _ => 174,
                    }
                };
                self.res(code, t, &[l, r])
            }
            LAnd | LOr => unreachable!(),
        })
    }

    fn ty_cache_u(&mut self, t: &Type) -> Result<Id, Error> {
        self.ty(&t.with_scalar(Scalar::U32), false)
    }

    /// The divisor with zero (and for signed values the MIN / -1 overflow) replaced by 1, so division never traps and
    /// gives the lhs (or 0 for a remainder), as WGSL specifies.
    fn safe_divisor(&mut self, l: Id, r: Id, ty: &Type, rhs: &Expr) -> Result<Id, Error> {
        if let ExprKind::Const(c) = &rhs.kind {
            let safe = match c {
                Const::U32(v) => *v != 0,
                Const::I32(v) => *v != 0 && *v != -1,
                Const::Composite(p) => p.iter().all(|c| {
                    matches!(c, Const::U32(v) if *v != 0) || matches!(c, Const::I32(v) if *v != 0 && *v != -1)
                }),
                _ => false,
            };
            if safe {
                return Ok(r);
            }
        }
        let sc = ty.scalar().unwrap();
        let n = ty.lanes();
        let t = self.ty(ty, false)?;
        let bty = self.ty(&Type::BOOL.with_lanes_pub(n), false)?;
        let zero = self.const_of(ty, &splat_scalar(sc, 0, n))?;
        let one = self.const_of(ty, &splat_scalar(sc, 1, n))?;
        let mut bad = self.res(170, bty, &[r, zero]);
        if sc == Scalar::I32 {
            let minus1 = self.const_of(ty, &splat_scalar(sc, u32::MAX as i64, n))?;
            let min = self.const_of(ty, &splat_scalar(sc, i32::MIN as i64, n))?;
            let a = self.res(170, bty, &[r, minus1]);
            let b = self.res(170, bty, &[l, min]);
            let both = self.res(167, bty, &[a, b]);
            bad = self.res(166, bty, &[bad, both]);
        }
        Ok(self.res(169, t, &[bad, one, r]))
    }

    fn convert(&mut self, x: &Expr, a: &Expr) -> Result<Id, Error> {
        let v = self.value(a)?;
        let t = self.ty(&x.ty, false)?;
        let (from, to) = (a.ty.scalar().unwrap(), x.ty.scalar().unwrap());
        let n = x.ty.lanes();
        Ok(match (from, to) {
            (f, t2) if f == t2 => v,
            (Scalar::I32, Scalar::U32) | (Scalar::U32, Scalar::I32) => self.res(124, t, &[v]),
            (Scalar::I32, Scalar::F32) => self.res(111, t, &[v]),
            (Scalar::U32, Scalar::F32) => self.res(112, t, &[v]),
            (Scalar::F32, Scalar::I32) => {
                let (lo, hi) = (
                    self.const_of(&a.ty, &splat_scalar(Scalar::F32, f32::to_bits(-2147483648.0) as i64, n))?,
                    self.const_of(&a.ty, &splat_scalar(Scalar::F32, f32::to_bits(2147483520.0) as i64, n))?,
                );
                let ft = self.ty_of(&a.ty)?;
                let c = self.ext(ft, 43, &[v, lo, hi]);
                self.res(110, t, &[c])
            }
            (Scalar::F32, Scalar::U32) => {
                let (lo, hi) = (
                    self.const_of(&a.ty, &splat_scalar(Scalar::F32, 0, n))?,
                    self.const_of(&a.ty, &splat_scalar(Scalar::F32, f32::to_bits(4294967040.0) as i64, n))?,
                );
                let ft = self.ty_of(&a.ty)?;
                let c = self.ext(ft, 43, &[v, lo, hi]);
                self.res(109, t, &[c])
            }
            (Scalar::Bool, s) => {
                let (one, zero) = match s {
                    Scalar::F32 => (Const::F32(1.0), Const::F32(0.0)),
                    Scalar::I32 => (Const::I32(1), Const::I32(0)),
                    _ => (Const::U32(1), Const::U32(0)),
                };
                let (one, zero) = (self.const_of(&Type::Scalar(s), &one)?, self.const_of(&Type::Scalar(s), &zero)?);
                if n > 1 {
                    let o = self.splat(one, &x.ty)?;
                    let z = self.splat(zero, &x.ty)?;
                    self.res(169, t, &[v, o, z])
                } else {
                    self.res(169, t, &[v, one, zero])
                }
            }
            (f, Scalar::Bool) => {
                #[allow(clippy::if_same_then_else)]
                let zero = if f == Scalar::F32 { splat_scalar(f, 0, n) } else { splat_scalar(f, 0, n) };
                let z = self.const_of(&a.ty, &zero)?;
                self.res(if f == Scalar::F32 { 183 } else { 171 }, t, &[v, z])
            }
            _ => return e("unsupported conversion"),
        })
    }

    fn ty_of(&mut self, t: &Type) -> Result<Id, Error> {
        self.ty(t, false)
    }

    fn builtin(&mut self, x: &Expr, b: Builtin, args: &[Expr]) -> Result<Id, Error> {
        use Builtin as B;
        let t = self.ty(&x.ty, false)?;
        // Barriers and atomics first: they take places, not values.
        match b {
            B::WorkgroupBarrier => {
                let (wg, sem) = (self.const_u32(2), self.const_u32(0x108));
                self.op(224, &[wg, wg, sem]);
                return self.const_u32_id();
            }
            B::StorageBarrier => {
                let (wg, dev, sem) = (self.const_u32(2), self.const_u32(1), self.const_u32(0x48));
                self.op(224, &[wg, dev, sem]);
                return self.const_u32_id();
            }
            B::ArrayLength => return self.array_length(&args[0]),
            B::AtomicLoad
            | B::AtomicStore
            | B::AtomicAdd
            | B::AtomicSub
            | B::AtomicMax
            | B::AtomicMin
            | B::AtomicAnd
            | B::AtomicOr
            | B::AtomicXor
            | B::AtomicExchange => return self.atomic(x, b, args),
            _ => {}
        }
        let mut vals = Vec::new();
        for a in args {
            vals.push(self.value(a)?);
        }
        let a0 = args.first();
        let float = a0.is_some_and(|a| a.ty.scalar() == Some(Scalar::F32));
        let signed = a0.is_some_and(|a| a.ty.scalar() == Some(Scalar::I32));
        let n = x.ty.lanes();
        Ok(match b {
            B::Abs => {
                if float {
                    self.ext(t, 4, &vals)
                } else if signed {
                    self.ext(t, 5, &vals)
                } else {
                    vals[0]
                }
            }
            B::Sign => self.ext(t, if float { 6 } else { 7 }, &vals),
            B::Acos => self.ext(t, 17, &vals),
            B::Asin => self.ext(t, 16, &vals),
            B::Atan => self.ext(t, 18, &vals),
            B::Atan2 => self.ext(t, 25, &vals),
            B::Ceil => self.ext(t, 9, &vals),
            B::Cos => self.ext(t, 14, &vals),
            B::Cosh => self.ext(t, 20, &vals),
            B::Exp => self.ext(t, 27, &vals),
            B::Exp2 => self.ext(t, 29, &vals),
            B::Floor => self.ext(t, 8, &vals),
            B::Fract => self.ext(t, 10, &vals),
            B::InverseSqrt => self.ext(t, 32, &vals),
            B::Log => self.ext(t, 28, &vals),
            B::Log2 => self.ext(t, 30, &vals),
            B::Round => self.ext(t, 2, &vals),
            B::Sin => self.ext(t, 13, &vals),
            B::Sinh => self.ext(t, 19, &vals),
            B::Sqrt => self.ext(t, 31, &vals),
            B::Tan => self.ext(t, 15, &vals),
            B::Tanh => self.ext(t, 21, &vals),
            B::Trunc => self.ext(t, 3, &vals),
            B::Pow => self.ext(t, 26, &vals),
            B::Step => self.ext(t, 48, &vals),
            B::Fma => self.ext(t, 50, &vals),
            B::Smoothstep => self.ext(t, 49, &vals),
            B::Saturate => {
                let (z, o) = (
                    self.const_of(&x.ty, &splat_scalar(Scalar::F32, 0, n))?,
                    self.const_of(&x.ty, &splat_scalar(Scalar::F32, f32::to_bits(1.0) as i64, n))?,
                );
                self.ext(t, 43, &[vals[0], z, o])
            }
            B::Max => self.ext(
                t,
                if float {
                    40
                } else if signed {
                    42
                } else {
                    41
                },
                &vals,
            ),
            B::Min => self.ext(
                t,
                if float {
                    37
                } else if signed {
                    39
                } else {
                    38
                },
                &vals,
            ),
            B::Clamp => self.ext(
                t,
                if float {
                    43
                } else if signed {
                    45
                } else {
                    44
                },
                &vals,
            ),
            B::Mix => {
                let third =
                    if args[2].ty.lanes() == 1 && x.ty.lanes() > 1 { self.splat(vals[2], &x.ty)? } else { vals[2] };
                self.ext(t, 46, &[vals[0], vals[1], third])
            }
            B::Dot => {
                if float {
                    self.res(148, t, &vals)
                } else {
                    // Integer dot product: no instruction without an extension, so sum the products.
                    let lanes = args[0].ty.lanes() as u32;
                    let mut acc = None;
                    for k in 0..lanes {
                        let a = self.res(81, t, &[vals[0], k]);
                        let b2 = self.res(81, t, &[vals[1], k]);
                        let p = self.res(132, t, &[a, b2]);
                        acc = Some(match acc {
                            None => p,
                            Some(s) => self.res(128, t, &[s, p]),
                        });
                    }
                    acc.unwrap()
                }
            }
            B::Length => self.ext(t, 66, &vals),
            B::Distance => self.ext(t, 67, &vals),
            B::Normalize => self.ext(t, 69, &vals),
            B::Cross => self.ext(t, 68, &vals),
            B::CountOneBits => self.res(205, t, &vals),
            B::ReverseBits => self.res(204, t, &vals),
            B::FirstLeadingBit => self.ext(t, if signed { 74 } else { 75 }, &vals),
            B::FirstTrailingBit => self.ext(t, 73, &vals),
            B::CountLeadingZeros => {
                let u = self.ty(&x.ty.with_scalar(Scalar::U32), false)?;
                let v = if signed { self.res(124, u, &[vals[0]]) } else { vals[0] };
                let msb = self.ext(u, 75, &[v]);
                let c31 = self.const_of(&x.ty.with_scalar(Scalar::U32), &splat_scalar(Scalar::U32, 31, n))?;
                let r = self.res(130, u, &[c31, msb]);
                if signed { self.res(124, t, &[r]) } else { r }
            }
            B::CountTrailingZeros => {
                let u = self.ty(&x.ty.with_scalar(Scalar::U32), false)?;
                let v = if signed { self.res(124, u, &[vals[0]]) } else { vals[0] };
                let lsb = self.ext(u, 73, &[v]);
                let zero = self.const_of(&x.ty.with_scalar(Scalar::U32), &splat_scalar(Scalar::U32, 0, n))?;
                let c32 = self.const_of(&x.ty.with_scalar(Scalar::U32), &splat_scalar(Scalar::U32, 32, n))?;
                let bty = self.ty(&Type::BOOL.with_lanes_pub(n), false)?;
                let is0 = self.res(170, bty, &[v, zero]);
                let r = self.res(169, u, &[is0, c32, lsb]);
                if signed { self.res(124, t, &[r]) } else { r }
            }
            B::ExtractBits | B::InsertBits => {
                let insert = b == B::InsertBits;
                let (off_i, cnt_i) = if insert { (2, 3) } else { (1, 2) };
                let u = self.scalar(Scalar::U32);
                let c32 = self.const_u32(32);
                let off = self.ext(u, 38, &[vals[off_i], c32]);
                let room = self.res(130, u, &[c32, off]);
                let cnt = self.ext(u, 38, &[vals[cnt_i], room]);
                if insert {
                    self.res(201, t, &[vals[0], vals[1], off, cnt])
                } else {
                    self.res(if signed { 202 } else { 203 }, t, &[vals[0], off, cnt])
                }
            }
            B::Select => {
                let c = if args[2].ty.lanes() == 1 && x.ty.lanes() > 1 {
                    let bty = self.ty(&Type::BOOL.with_lanes_pub(x.ty.lanes()), false)?;
                    self.res(80, bty, &vec![vals[2]; x.ty.lanes() as usize])
                } else {
                    vals[2]
                };
                self.res(169, t, &[c, vals[1], vals[0]])
            }
            B::All => {
                if args[0].ty.lanes() == 1 {
                    vals[0]
                } else {
                    self.res(155, t, &vals)
                }
            }
            B::Any => {
                if args[0].ty.lanes() == 1 {
                    vals[0]
                } else {
                    self.res(154, t, &vals)
                }
            }
            B::Pack2x16Float => self.ext(t, 58, &vals),
            B::Unpack2x16Float => self.ext(t, 62, &vals),
            _ => return e(format!("builtin {b:?} is not implemented")),
        })
    }

    fn const_u32_id(&mut self) -> Result<Id, Error> {
        Ok(self.const_u32(0))
    }

    fn array_length(&mut self, a: &Expr) -> Result<Id, Error> {
        let u = self.scalar(Scalar::U32);
        let (g, member) = match &a.kind {
            ExprKind::Global(g) => (*g, 0),
            ExprKind::Member(b, k) => match &b.kind {
                ExprKind::Global(g) => (*g, *k),
                _ => return e("arrayLength needs a buffer array"),
            },
            _ => return e("arrayLength needs a buffer array"),
        };
        let var = self.globals.get(&g).ok_or_else(|| Error::new(0, "arrayLength of an unused buffer"))?.var;
        Ok(self.res(68, u, &[var, member]))
    }

    fn atomic(&mut self, x: &Expr, b: Builtin, args: &[Expr]) -> Result<Id, Error> {
        use Builtin as B;
        let place = self.place(&args[0])?.ok_or_else(|| Error::new(0, "an atomic operation needs a variable"))?;
        let scope = if place.class == Class::Workgroup { self.const_u32(2) } else { self.const_u32(1) };
        let sem = self.const_u32(0);
        let s = match &place.ty {
            Type::Atomic(s) => *s,
            _ => return e("not an atomic"),
        };
        let st = self.scalar(s);
        match b {
            B::AtomicLoad => Ok(self.res(227, st, &[place.ptr, scope, sem])),
            B::AtomicStore => {
                let v = self.value(&args[1])?;
                self.op(228, &[place.ptr, scope, sem, v]);
                self.const_u32_id()
            }
            _ => {
                let v = self.value(&args[1])?;
                let code = match (b, s) {
                    (B::AtomicAdd, _) => 234,
                    (B::AtomicSub, _) => 235,
                    (B::AtomicMax, Scalar::I32) => 238,
                    (B::AtomicMax, _) => 239,
                    (B::AtomicMin, Scalar::I32) => 236,
                    (B::AtomicMin, _) => 237,
                    (B::AtomicAnd, _) => 240,
                    (B::AtomicOr, _) => 241,
                    (B::AtomicXor, _) => 242,
                    _ => 229,
                };
                let _ = x;
                Ok(self.res(code, st, &[place.ptr, scope, sem, v]))
            }
        }
    }
}

fn splat_scalar(s: Scalar, bits: i64, n: u8) -> Const {
    let one = match s {
        Scalar::Bool => Const::Bool(bits != 0),
        Scalar::I32 => Const::I32(bits as i32),
        Scalar::U32 => Const::U32(bits as u32),
        Scalar::F32 => Const::F32(f32::from_bits(bits as u32)),
    };
    // Float constants are passed as bit patterns (zero is the same pattern); small ints are values.
    if n == 1 { one } else { Const::Composite(vec![one; n as usize]) }
}

fn splat_const(v: u32, n: u8) -> Const {
    if n == 1 { Const::U32(v) } else { Const::Composite(vec![Const::U32(v); n as usize]) }
}

impl Type {
    fn with_lanes_pub(&self, n: u8) -> Type {
        let s = self.scalar().unwrap_or(Scalar::Bool);
        if n == 1 { Type::Scalar(s) } else { Type::Vector(n, s) }
    }
}

/// Text form for debugging.
pub fn disassemble_header(words: &[u32]) -> String {
    let mut s = String::new();
    let _ = write!(s, "SPIR-V {} words, bound {}", words.len(), words.get(3).copied().unwrap_or(0));
    s
}
