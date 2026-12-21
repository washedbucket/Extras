//! The checker: resolves names, infers and checks types (including abstract numeric literals), folds constants and
//! lowers `for`, `while` and compound assignment, producing an `ir::Module`.

use std::collections::HashMap;

use super::Error;
use super::ast::{self, Decl, ExprKind as A, StmtKind as S};
use super::fold;
use super::ir::*;
use super::lex::Suffix;

pub fn check(decls: &[Decl]) -> Result<Module, Error> {
    let mut s = Sema::default();
    s.module(decls)?;
    Ok(s.m)
}

#[derive(Clone)]
enum Binding {
    Local(usize, bool),
    Param(usize),
    Const(Type, Const),
}

#[derive(Default)]
struct Sema {
    m: Module,
    structs: HashMap<String, usize>,
    aliases: HashMap<String, Type>,
    consts: HashMap<String, (Type, Const)>,
    globals: HashMap<String, usize>,
    fns: HashMap<String, usize>,
    /// the function being checked
    scopes: Vec<HashMap<String, Binding>>,
    locals: Vec<Local>,
    params: Vec<Type>,
    ret: Option<Type>,
    loops: u32,
    switches: u32,
}

fn err<T>(line: u32, msg: impl Into<String>) -> Result<T, Error> {
    Err(Error::new(line, msg))
}

fn lit(ty: Type, c: Const) -> Expr {
    Expr { ty, kind: ExprKind::Const(c) }
}

impl Sema {
    fn module(&mut self, decls: &[Decl]) -> Result<(), Error> {
        for (n, t) in [
            ("vec2f", Type::Vector(2, Scalar::F32)),
            ("vec3f", Type::Vector(3, Scalar::F32)),
            ("vec4f", Type::Vector(4, Scalar::F32)),
            ("vec2i", Type::Vector(2, Scalar::I32)),
            ("vec3i", Type::Vector(3, Scalar::I32)),
            ("vec4i", Type::Vector(4, Scalar::I32)),
            ("vec2u", Type::Vector(2, Scalar::U32)),
            ("vec3u", Type::Vector(3, Scalar::U32)),
            ("vec4u", Type::Vector(4, Scalar::U32)),
        ] {
            self.aliases.insert(n.to_string(), t);
        }
        // Structs first, repeating until the ones that name later structs resolve.
        let mut pending: Vec<&Decl> =
            decls.iter().filter(|d| matches!(d, Decl::Struct { .. } | Decl::Alias { .. })).collect();
        while !pending.is_empty() {
            let before = pending.len();
            let mut next = Vec::new();
            let mut last_err = None;
            for d in pending {
                match self.type_decl(d) {
                    Ok(()) => {}
                    Err(e) => {
                        last_err = Some(e);
                        next.push(d);
                    }
                }
            }
            if next.len() == before {
                return Err(last_err.unwrap());
            }
            pending = next;
        }
        for d in decls {
            match d {
                Decl::Const { name, ty, init, line } => {
                    let (t, c) = self.const_item(ty.as_ref(), init, *line)?;
                    self.consts.insert(name.clone(), (t, c));
                }
                Decl::Override { line, .. } => return err(*line, "`override` declarations are not supported"),
                Decl::Var(g) => self.global(g)?,
                _ => {}
            }
        }
        // Function signatures, then bodies (calls may point forward).
        let fns: Vec<&ast::FnDecl> =
            decls.iter().filter_map(|d| if let Decl::Fn(f) = d { Some(f) } else { None }).collect();
        for f in &fns {
            let params = f.params.iter().map(|p| self.resolve_type(&p.ty)).collect::<Result<Vec<_>, _>>()?;
            let ret = f.ret.as_ref().map(|t| self.resolve_type(t)).transpose()?;
            if self.fns.contains_key(&f.name) {
                return err(f.line, format!("function `{}` is defined twice", f.name));
            }
            self.fns.insert(f.name.clone(), self.m.functions.len());
            self.m.functions.push(Function {
                name: f.name.clone(),
                params,
                ret,
                locals: Vec::new(),
                body: Vec::new(),
                entry: None,
            });
        }
        for f in &fns {
            self.function(f)?;
        }
        Ok(())
    }

    fn type_decl(&mut self, d: &Decl) -> Result<(), Error> {
        match d {
            Decl::Alias { name, ty } => {
                let t = self.resolve_type(ty)?;
                self.aliases.insert(name.clone(), t);
            }
            Decl::Struct { name, members, line } => {
                let mut out = Vec::new();
                let (mut off, mut align) = (0u32, 1u32);
                for mem in members {
                    let ty = self.resolve_type(&mem.ty)?;
                    if matches!(ty, Type::Array(_, None)) && !std::ptr::eq(mem, members.last().unwrap()) {
                        return err(*line, "a runtime-sized array must be the last member");
                    }
                    let a = self.m.align_of(&ty);
                    off = off.div_ceil(a) * a;
                    let io = self.io_of(&mem.attrs, *line)?;
                    out.push(StructMember { io, name: mem.name.clone(), ty: ty.clone(), offset: off });
                    off += self.m.size_of(&ty);
                    align = align.max(a);
                }
                let size = off.div_ceil(align) * align;
                self.structs.insert(name.clone(), self.m.structs.len());
                self.m.structs.push(StructDef { name: name.clone(), members: out, size, align });
            }
            _ => {}
        }
        Ok(())
    }

    fn resolve_type(&self, t: &ast::TypeExpr) -> Result<Type, Error> {
        let line = t.line;
        let arg_type = |i: usize| -> Result<Type, Error> {
            match t.args.get(i) {
                Some(ast::TypeArg::Type(te)) => self.resolve_type(te),
                _ => err(line, format!("`{}` needs a type argument", t.name)),
            }
        };
        let scalar_arg = |i: usize| -> Result<Scalar, Error> {
            match arg_type(i)? {
                Type::Scalar(s) => Ok(s),
                _ => err(line, "expected a scalar type"),
            }
        };
        Ok(match t.name.as_str() {
            "bool" => Type::BOOL,
            "i32" => Type::I32,
            "u32" => Type::U32,
            "f32" => Type::F32,
            "f16" => return err(line, "f16 is not supported"),
            "vec2" => Type::Vector(2, scalar_arg(0)?),
            "vec3" => Type::Vector(3, scalar_arg(0)?),
            "vec4" => Type::Vector(4, scalar_arg(0)?),
            "atomic" => match scalar_arg(0)? {
                s @ (Scalar::I32 | Scalar::U32) => Type::Atomic(s),
                _ => return err(line, "atomics hold i32 or u32"),
            },
            "array" => {
                let elem = arg_type(0)?;
                let len = match t.args.get(1) {
                    None => None,
                    Some(ast::TypeArg::Expr(e)) => Some(self.array_len(e)?),
                    Some(ast::TypeArg::Type(te)) => match self.consts.get(&te.name) {
                        Some((_, c)) => Some(
                            const_u32(c).ok_or_else(|| Error::new(line, "array length must be a positive integer"))?,
                        ),
                        None => return err(line, format!("unknown name `{}` as an array length", te.name)),
                    },
                };
                Type::Array(Box::new(elem), len)
            }
            "mat2x2" | "mat3x3" | "mat4x4" | "mat2x3" | "mat3x2" | "mat2x4" | "mat4x2" | "mat3x4" | "mat4x3" => {
                return err(line, "matrices are not supported");
            }
            name => {
                if let Some(&i) = self.structs.get(name) {
                    Type::Struct(i)
                } else if let Some(t) = self.aliases.get(name) {
                    t.clone()
                } else {
                    return err(line, format!("unknown type `{name}`"));
                }
            }
        })
    }

    fn array_len(&self, e: &ast::Expr) -> Result<u32, Error> {
        let mut probe = Sema {
            m: Module::default(),
            consts: self.consts.clone(),
            structs: self.structs.clone(),
            aliases: self.aliases.clone(),
            ..Default::default()
        };
        probe.m.structs = self.m.structs.clone();
        probe.scopes.push(HashMap::new());
        let v = probe.expr(e)?;
        match v.kind {
            ExprKind::Const(c) => const_u32(&c)
                .filter(|&n| n > 0)
                .ok_or_else(|| Error::new(e.line, "array length must be a positive integer")),
            _ => err(e.line, "array length must be a constant"),
        }
    }

    fn const_item(&mut self, ty: Option<&ast::TypeExpr>, init: &ast::Expr, line: u32) -> Result<(Type, Const), Error> {
        self.scopes.push(HashMap::new());
        let mut e = self.expr(init);
        if let (Ok(v), Some(t)) = (&e, ty) {
            let t = self.resolve_type(t)?;
            e = self.coerce(v.clone(), &t, line);
        }
        self.scopes.pop();
        let e = e?;
        match e.kind {
            ExprKind::Const(c) => Ok((e.ty, c)),
            _ => err(line, "a `const` needs a constant expression"),
        }
    }

    fn global(&mut self, g: &ast::GlobalVar) -> Result<(), Error> {
        let space = match (g.space.as_deref(), g.access.as_deref()) {
            (Some("private"), None) => Space::Private,
            (Some("workgroup"), None) => Space::Workgroup,
            (Some("uniform"), None) => Space::Uniform,
            (Some("storage"), None | Some("read")) => Space::StorageRead,
            (Some("storage"), Some("read_write")) => Space::StorageReadWrite,
            (Some("storage"), Some("write")) => {
                return err(g.line, "write-only storage is not supported, use read_write");
            }
            (None, _) => return err(g.line, "a module-scope `var` needs an address space"),
            (Some(other), _) => return err(g.line, format!("unsupported address space `{other}`")),
        };
        let attr = |name: &str| -> Result<Option<u32>, Error> {
            let Some(a) = g.attrs.iter().find(|a| a.name == name) else { return Ok(None) };
            let e = a.args.first().ok_or_else(|| Error::new(g.line, format!("@{name} needs a value")))?;
            Ok(Some(self.array_len_or_zero(e)?))
        };
        let binding = match space {
            Space::Uniform | Space::StorageRead | Space::StorageReadWrite => {
                let group = attr("group")?.ok_or_else(|| Error::new(g.line, "a resource needs @group"))?;
                let binding = attr("binding")?.ok_or_else(|| Error::new(g.line, "a resource needs @binding"))?;
                Some((group, binding))
            }
            _ => None,
        };
        let declared = g.ty.as_ref().map(|t| self.resolve_type(t)).transpose()?;
        let mut init = None;
        let mut ty = declared.clone();
        if let Some(e) = &g.init {
            let (t, c) = self.const_item(g.ty.as_ref(), e, g.line)?;
            let t = declared.unwrap_or_else(|| concrete_of(&t));
            let c =
                self.coerce_const(&c, &t).ok_or_else(|| Error::new(g.line, "initializer does not match the type"))?;
            ty = Some(t);
            init = Some(c);
        }
        let ty = ty.ok_or_else(|| Error::new(g.line, "a `var` needs a type"))?;
        if matches!(ty, Type::Array(_, None)) && !matches!(space, Space::StorageRead | Space::StorageReadWrite) {
            return err(g.line, "a runtime-sized array must live in a storage buffer");
        }
        self.globals.insert(g.name.clone(), self.m.globals.len());
        self.m.globals.push(Global { name: g.name.clone(), ty, space, binding, init });
        Ok(())
    }

    fn array_len_or_zero(&self, e: &ast::Expr) -> Result<u32, Error> {
        match &e.kind {
            A::Int(v, _) => Ok(*v as u32),
            _ => {
                let mut probe = Sema { consts: self.consts.clone(), ..Default::default() };
                probe.scopes.push(HashMap::new());
                match probe.expr(e)?.kind {
                    ExprKind::Const(c) => {
                        const_u32(&c).ok_or_else(|| Error::new(e.line, "expected a constant integer"))
                    }
                    _ => err(e.line, "expected a constant integer"),
                }
            }
        }
    }

    fn io_of(&self, attrs: &[ast::Attr], line: u32) -> Result<Option<Io>, Error> {
        for a in attrs {
            if a.name == "location" {
                let e = a.args.first().ok_or_else(|| Error::new(line, "@location needs a number"))?;
                return Ok(Some(Io::Location(self.array_len_or_zero(e)?)));
            }
            if a.name == "builtin" {
                return Ok(match a.args.first().map(|e| &e.kind) {
                    Some(A::Ident(n)) => match n.as_str() {
                        "position" => Some(Io::Position),
                        "vertex_index" => Some(Io::VertexIndex),
                        "instance_index" => Some(Io::InstanceIndex),
                        // Compute builtins are read where the compute entry point is checked.
                        _ => None,
                    },
                    _ => return err(line, "@builtin needs a name"),
                });
            }
        }
        Ok(None)
    }

    fn stage_io(&self, ty: &Type, attrs: &[ast::Attr], line: u32) -> Result<Vec<Io>, Error> {
        if let Type::Struct(i) = ty {
            return self.m.structs[*i]
                .members
                .iter()
                .map(|m| m.io.ok_or_else(|| Error::new(line, "every member needs @location or @builtin")))
                .collect();
        }
        let io = self.io_of(attrs, line)?;
        Ok(vec![io.ok_or_else(|| Error::new(line, "a stage value needs @location or @builtin"))?])
    }

    fn function(&mut self, f: &ast::FnDecl) -> Result<(), Error> {
        let idx = self.fns[&f.name];
        self.scopes = vec![HashMap::new()];
        self.locals.clear();
        self.params = self.m.functions[idx].params.clone();
        self.ret = self.m.functions[idx].ret.clone();
        self.loops = 0;
        self.switches = 0;
        let is_entry = f.attrs.iter().any(|a| a.name == "compute");
        let graphics = if f.attrs.iter().any(|a| a.name == "vertex") {
            Some(Stage::Vertex)
        } else if f.attrs.iter().any(|a| a.name == "fragment") {
            Some(Stage::Fragment)
        } else {
            None
        };
        let mut inputs = Vec::new();
        for (i, p) in f.params.iter().enumerate() {
            self.scopes[0].insert(p.name.clone(), Binding::Param(i));
            if graphics.is_some() {
                continue;
            }
            if let Some(a) = p.attrs.iter().find(|a| a.name == "builtin") {
                let which = match a.args.first().map(|e| &e.kind) {
                    Some(A::Ident(n)) => n.as_str(),
                    _ => return err(f.line, "@builtin needs a name"),
                };
                let (b, ty) = match which {
                    "local_invocation_id" => (BuiltinInput::LocalInvocationId, Type::Vector(3, Scalar::U32)),
                    "global_invocation_id" => (BuiltinInput::GlobalInvocationId, Type::Vector(3, Scalar::U32)),
                    "workgroup_id" => (BuiltinInput::WorkgroupId, Type::Vector(3, Scalar::U32)),
                    "num_workgroups" => (BuiltinInput::NumWorkgroups, Type::Vector(3, Scalar::U32)),
                    "local_invocation_index" => (BuiltinInput::LocalInvocationIndex, Type::U32),
                    other => return err(f.line, format!("unsupported builtin `{other}`")),
                };
                if self.params[i] != ty {
                    return err(f.line, format!("builtin `{which}` has the wrong type"));
                }
                inputs.push((i, b));
            } else if is_entry {
                return err(f.line, "entry point parameters need @builtin");
            }
        }
        let mut entry = None;
        if is_entry {
            let size = f
                .attrs
                .iter()
                .find(|a| a.name == "workgroup_size")
                .ok_or_else(|| Error::new(f.line, "a compute shader needs @workgroup_size"))?;
            let mut ws = [1u32; 3];
            for (i, e) in size.args.iter().take(3).enumerate() {
                ws[i] = self.array_len_or_zero(e)?;
                if ws[i] == 0 {
                    return err(f.line, "workgroup size must be positive");
                }
            }
            if f.ret.is_some() {
                return err(f.line, "a compute entry point returns nothing");
            }
            entry = Some(Entry {
                stage: Stage::Compute,
                args: Vec::new(),
                outputs: Vec::new(),
                workgroup_size: ws,
                inputs,
            });
        }
        if let Some(stage) = graphics {
            let mut args = Vec::new();
            for (i, p) in f.params.iter().enumerate() {
                args.push(self.stage_io(&self.params[i], &p.attrs, f.line)?);
            }
            let outputs = match &self.ret {
                Some(ty) => self.stage_io(ty, &f.ret_attrs, f.line)?,
                None => Vec::new(),
            };
            if stage == Stage::Vertex && !outputs.contains(&Io::Position) {
                return err(f.line, "a vertex shader returns @builtin(position)");
            }
            entry = Some(Entry { stage, args, outputs, workgroup_size: [1; 3], inputs: Vec::new() });
        }
        let body = self.block(&f.body)?;
        let func = &mut self.m.functions[idx];
        func.body = body;
        func.locals = std::mem::take(&mut self.locals);
        func.entry = entry;
        Ok(())
    }

    fn block(&mut self, stmts: &[ast::Stmt]) -> Result<Vec<Stmt>, Error> {
        self.scopes.push(HashMap::new());
        let mut out = Vec::new();
        for s in stmts {
            self.stmt(s, &mut out)?;
        }
        self.scopes.pop();
        Ok(out)
    }

    fn new_local(&mut self, name: &str, ty: Type, mutable: bool) -> usize {
        let id = self.locals.len();
        self.locals.push(Local { name: name.to_string(), ty });
        self.scopes.last_mut().unwrap().insert(name.to_string(), Binding::Local(id, mutable));
        id
    }

    fn cond(&mut self, e: &ast::Expr) -> Result<Expr, Error> {
        let c = self.expr(e)?;
        if c.ty != Type::BOOL {
            return err(e.line, "a condition must be a bool");
        }
        Ok(c)
    }

    fn stmt(&mut self, s: &ast::Stmt, out: &mut Vec<Stmt>) -> Result<(), Error> {
        let line = s.line;
        match &s.kind {
            S::Let { name, ty, init } => {
                let v = self.expr(init)?;
                let v = match ty {
                    Some(t) => {
                        let t = self.resolve_type(t)?;
                        self.coerce(v, &t, line)?
                    }
                    None => self.concretize(v, line)?,
                };
                let id = self.new_local(name, v.ty.clone(), false);
                out.push(Stmt::Init(id, v));
            }
            S::Var { name, ty, init } => {
                let declared = ty.as_ref().map(|t| self.resolve_type(t)).transpose()?;
                let v = match (init, &declared) {
                    (Some(i), Some(t)) => {
                        let v = self.expr(i)?;
                        self.coerce(v, t, line)?
                    }
                    (Some(i), None) => {
                        let v = self.expr(i)?;
                        self.concretize(v, line)?
                    }
                    (None, Some(t)) => lit(t.clone(), fold::zero(&self.m, t)),
                    (None, None) => return err(line, "a `var` needs a type or an initializer"),
                };
                let id = self.new_local(name, v.ty.clone(), true);
                out.push(Stmt::Init(id, v));
            }
            S::Const { name, ty, init } => {
                let (t, c) = self.const_item(ty.as_ref(), init, line)?;
                self.scopes.last_mut().unwrap().insert(name.clone(), Binding::Const(t, c));
            }
            S::Assign { target: None, value, .. } => {
                let v = self.expr(value)?;
                out.push(Stmt::Expr(v));
            }
            S::Assign { target: Some(t), op, value } => {
                let target = self.expr(t)?;
                self.check_assignable(&target, line)?;
                let rhs = self.expr(value)?;
                let v = match op {
                    None => self.coerce(rhs, &target.ty, line)?,
                    Some(op) => {
                        let r = self.binary(*op, target.clone(), rhs, line)?;
                        self.coerce(r, &target.ty, line)?
                    }
                };
                out.push(Stmt::Assign(target, v));
            }
            S::Step { target, up } => {
                let target = self.expr(target)?;
                self.check_assignable(&target, line)?;
                let one = match target.ty.scalar() {
                    Some(Scalar::I32) => Const::I32(1),
                    Some(Scalar::U32) => Const::U32(1),
                    _ => return err(line, "`++` and `--` need an integer"),
                };
                if target.ty.lanes() != 1 {
                    return err(line, "`++` and `--` need a scalar");
                }
                let r = self.binary(
                    if *up { BinOp::Add } else { BinOp::Sub },
                    target.clone(),
                    lit(target.ty.clone(), one),
                    line,
                )?;
                out.push(Stmt::Assign(target, r));
            }
            S::If { cond, then, els } => {
                let c = self.cond(cond)?;
                let t = self.block(then)?;
                let e = match els {
                    Some(b) => self.block(b)?,
                    None => Vec::new(),
                };
                out.push(Stmt::If(c, t, e));
            }
            S::While { cond, body } => {
                self.scopes.push(HashMap::new());
                let c = self.cond(cond)?;
                self.loops += 1;
                let mut b = vec![Stmt::If(
                    Expr { ty: Type::BOOL, kind: ExprKind::Unary(UnOp::Not, Box::new(c)) },
                    vec![Stmt::Break],
                    vec![],
                )];
                b.extend(self.block(body)?);
                self.loops -= 1;
                self.scopes.pop();
                out.push(Stmt::Loop(b, vec![], None));
            }
            S::For { init, cond, step, body } => {
                self.scopes.push(HashMap::new());
                let mut scope = Vec::new();
                if let Some(i) = init {
                    self.stmt(i, &mut scope)?;
                }
                // The continuing block sees the body's names.
                let mut b = Vec::new();
                if let Some(c) = cond {
                    let c = self.cond(c)?;
                    b.push(Stmt::If(
                        Expr { ty: Type::BOOL, kind: ExprKind::Unary(UnOp::Not, Box::new(c)) },
                        vec![Stmt::Break],
                        vec![],
                    ));
                }
                self.loops += 1;
                b.extend(self.block(body)?);
                self.loops -= 1;
                let mut cont = Vec::new();
                if let Some(st) = step {
                    self.stmt(st, &mut cont)?;
                }
                self.scopes.pop();
                scope.push(Stmt::Loop(b, cont, None));
                out.push(Stmt::Block(scope));
            }
            S::Loop { body, continuing, break_if } => {
                self.scopes.push(HashMap::new());
                self.loops += 1;
                let mut b = Vec::new();
                for st in body {
                    self.stmt(st, &mut b)?;
                }
                let mut cont = Vec::new();
                for st in continuing {
                    self.stmt(st, &mut cont)?;
                }
                let bi = break_if.as_ref().map(|e| self.cond(e)).transpose()?;
                self.loops -= 1;
                self.scopes.pop();
                out.push(Stmt::Loop(b, cont, bi));
            }
            S::Switch { value, cases } => {
                let v = self.expr(value)?;
                let v = match v.ty {
                    Type::AbstractInt => self.coerce(v, &Type::I32, line)?,
                    _ => v,
                };
                if !matches!(v.ty, Type::Scalar(Scalar::I32 | Scalar::U32)) {
                    return err(line, "a switch needs an i32 or u32");
                }
                self.switches += 1;
                let mut out_cases = Vec::new();
                for c in cases {
                    let mut sel = Vec::new();
                    for s in &c.selectors {
                        sel.push(match s {
                            None => None,
                            Some(e) => {
                                let e = self.expr(e)?;
                                let e = self.coerce(e, &v.ty, line)?;
                                match e.kind {
                                    ExprKind::Const(Const::I32(n)) => Some(n as i64),
                                    ExprKind::Const(Const::U32(n)) => Some(n as i64),
                                    _ => return err(line, "a case selector must be a constant"),
                                }
                            }
                        });
                    }
                    out_cases.push((sel, self.block(&c.body)?));
                }
                self.switches -= 1;
                out.push(Stmt::Switch(v, out_cases));
            }
            S::Break => {
                if self.loops == 0 && self.switches == 0 {
                    return err(line, "`break` outside a loop or switch");
                }
                out.push(Stmt::Break);
            }
            S::Continue => {
                if self.loops == 0 {
                    return err(line, "`continue` outside a loop");
                }
                out.push(Stmt::Continue);
            }
            S::Return(v) => {
                let value = match (v, self.ret.clone()) {
                    (None, None) => None,
                    (Some(e), Some(t)) => {
                        let v = self.expr(e)?;
                        Some(self.coerce(v, &t, line)?)
                    }
                    (None, Some(_)) => return err(line, "this function must return a value"),
                    (Some(_), None) => return err(line, "this function returns nothing"),
                };
                out.push(Stmt::Return(value));
            }
            S::Discard => return err(line, "`discard` is only for fragment shaders"),
            S::Call(e) => {
                let v = self.expr(e)?;
                out.push(Stmt::Expr(v));
            }
            S::Block(b) => {
                let inner = self.block(b)?;
                out.push(Stmt::Block(inner));
            }
        }
        Ok(())
    }

    fn check_assignable(&self, e: &Expr, line: u32) -> Result<(), Error> {
        match &e.kind {
            ExprKind::Local(i) => {
                // `let` locals are immutable; the checker marks them in their binding, so look the name up.
                let name = &self.locals[*i].name;
                for scope in self.scopes.iter().rev() {
                    if let Some(Binding::Local(id, mutable)) = scope.get(name)
                        && id == i
                    {
                        return if *mutable {
                            Ok(())
                        } else {
                            err(line, format!("`{name}` is a `let` and cannot be assigned"))
                        };
                    }
                }
                Ok(())
            }
            ExprKind::Global(i) => match self.m.globals[*i].space {
                Space::Private | Space::Workgroup | Space::StorageReadWrite => Ok(()),
                _ => err(line, format!("`{}` is read-only", self.m.globals[*i].name)),
            },
            ExprKind::Member(b, _) | ExprKind::Index(b, _) => self.check_assignable(b, line),
            ExprKind::Swizzle(b, lanes) if lanes.len() == 1 => self.check_assignable(b, line),
            _ => err(line, "this cannot be assigned to"),
        }
    }

    /// ---- expressions ----
    fn lookup(&self, name: &str) -> Option<Binding> {
        for s in self.scopes.iter().rev() {
            if let Some(b) = s.get(name) {
                return Some(b.clone());
            }
        }
        self.consts.get(name).map(|(t, c)| Binding::Const(t.clone(), c.clone()))
    }

    fn expr(&mut self, e: &ast::Expr) -> Result<Expr, Error> {
        let line = e.line;
        match &e.kind {
            A::Int(v, suffix) => Ok(match suffix {
                Suffix::U => lit(
                    Type::U32,
                    Const::U32(u32::try_from(*v).map_err(|_| Error::new(line, "u32 literal out of range"))?),
                ),
                Suffix::I => lit(
                    Type::I32,
                    Const::I32(i32::try_from(*v).map_err(|_| Error::new(line, "i32 literal out of range"))?),
                ),
                Suffix::F => lit(Type::F32, Const::F32(*v as f32)),
                Suffix::H => return err(line, "f16 is not supported"),
                Suffix::None => lit(
                    Type::AbstractInt,
                    Const::AInt(i64::try_from(*v).map_err(|_| Error::new(line, "integer literal out of range"))?),
                ),
            }),
            A::Float(v, suffix) => Ok(match suffix {
                Suffix::F => lit(Type::F32, Const::F32(*v as f32)),
                Suffix::H => return err(line, "f16 is not supported"),
                _ => lit(Type::AbstractFloat, Const::AFloat(*v)),
            }),
            A::Bool(b) => Ok(lit(Type::BOOL, Const::Bool(*b))),
            A::Ident(name) => match self.lookup(name) {
                Some(Binding::Local(i, _)) => Ok(Expr { ty: self.locals[i].ty.clone(), kind: ExprKind::Local(i) }),
                Some(Binding::Param(i)) => Ok(Expr { ty: self.params[i].clone(), kind: ExprKind::Param(i) }),
                Some(Binding::Const(t, c)) => Ok(lit(t, c)),
                None => match self.globals.get(name) {
                    Some(&g) => Ok(Expr { ty: self.m.globals[g].ty.clone(), kind: ExprKind::Global(g) }),
                    None => err(line, format!("unknown name `{name}`")),
                },
            },
            A::Unary(op, inner) => self.unary(*op, inner, line),
            A::Binary(op, l, r) => {
                let l = self.expr(l)?;
                // `&&` and `||` short-circuit, so the right side is checked as an ordinary expression either way.
                let r = self.expr(r)?;
                self.binary(*op, l, r, line)
            }
            A::Member(base, name) => {
                let b = self.expr(base)?;
                self.member(b, name, line)
            }
            A::Index(base, idx) => {
                let b = self.expr(base)?;
                let i = self.expr(idx)?;
                self.index(b, i, line)
            }
            A::Call { name, targs, args } => self.call(name, targs.as_deref(), args, line),
        }
    }

    fn unary(&mut self, op: ast::UnOp, inner: &ast::Expr, line: u32) -> Result<Expr, Error> {
        match op {
            ast::UnOp::AddrOf => {
                let v = self.expr(inner)?;
                Ok(v)
            }
            ast::UnOp::Deref => self.expr(inner),
            ast::UnOp::Neg | ast::UnOp::Not | ast::UnOp::BitNot => {
                let v = self.expr(inner)?;
                let (o, ok) = match op {
                    ast::UnOp::Neg => (
                        UnOp::Neg,
                        matches!(v.ty.scalar(), Some(Scalar::I32 | Scalar::F32))
                            || matches!(v.ty, Type::AbstractInt | Type::AbstractFloat),
                    ),
                    ast::UnOp::Not => (UnOp::Not, v.ty.scalar() == Some(Scalar::Bool)),
                    _ => (
                        UnOp::BitNot,
                        matches!(v.ty.scalar(), Some(Scalar::I32 | Scalar::U32)) || v.ty == Type::AbstractInt,
                    ),
                };
                if !ok {
                    return err(line, format!("this operator cannot be applied to {}", self.ty_name(&v.ty)));
                }
                if let ExprKind::Const(c) = &v.kind
                    && let Some(f) = fold::unary(o, c)
                {
                    return Ok(lit(v.ty, f));
                }
                Ok(Expr { ty: v.ty.clone(), kind: ExprKind::Unary(o, Box::new(v)) })
            }
        }
    }

    fn ty_name(&self, t: &Type) -> String {
        match t {
            Type::Scalar(s) => format!("{s:?}").to_lowercase(),
            Type::Vector(n, s) => format!("vec{n}<{}>", format!("{s:?}").to_lowercase()),
            Type::Array(e, n) => {
                format!("array<{}{}>", self.ty_name(e), n.map(|n| format!(", {n}")).unwrap_or_default())
            }
            Type::Struct(i) => self.m.structs[*i].name.clone(),
            Type::Atomic(s) => format!("atomic<{}>", format!("{s:?}").to_lowercase()),
            Type::AbstractInt => "an integer literal".into(),
            Type::AbstractFloat => "a float literal".into(),
        }
    }

    pub fn concretize(&self, e: Expr, line: u32) -> Result<Expr, Error> {
        match e.ty {
            Type::AbstractInt => self.coerce(e, &Type::I32, line),
            Type::AbstractFloat => self.coerce(e, &Type::F32, line),
            _ => Ok(e),
        }
    }

    fn coerce_const(&self, c: &Const, to: &Type) -> Option<Const> {
        match to {
            Type::Scalar(s) => fold::convert(c, *s),
            Type::Vector(_, s) => match c {
                Const::Composite(v) => {
                    Some(Const::Composite(v.iter().map(|x| fold::convert(x, *s)).collect::<Option<_>>()?))
                }
                _ => None,
            },
            Type::Array(e, _) => match c {
                Const::Composite(v) => {
                    Some(Const::Composite(v.iter().map(|x| self.coerce_const(x, e)).collect::<Option<_>>()?))
                }
                _ => None,
            },
            Type::Struct(i) => match c {
                Const::Composite(v) => Some(Const::Composite(
                    v.iter()
                        .zip(&self.m.structs[*i].members)
                        .map(|(x, m)| self.coerce_const(x, &m.ty))
                        .collect::<Option<_>>()?,
                )),
                _ => None,
            },
            _ => None,
        }
    }

    /// Converts an abstract literal to the type a context needs; other types must match exactly.
    pub fn coerce(&self, e: Expr, to: &Type, line: u32) -> Result<Expr, Error> {
        if &e.ty == to {
            return Ok(e);
        }
        if e.ty.is_abstract()
            && let ExprKind::Const(c) = &e.kind
            && let Type::Scalar(s) = to
        {
            let ok = matches!(
                (&e.ty, s),
                (Type::AbstractInt, Scalar::I32 | Scalar::U32 | Scalar::F32) | (Type::AbstractFloat, Scalar::F32)
            );
            if ok {
                if let Some(v) = fold::convert(c, *s) {
                    return Ok(lit(to.clone(), v));
                }
                return err(line, format!("the value does not fit {}", self.ty_name(to)));
            }
        }
        err(line, format!("expected {}, found {}", self.ty_name(to), self.ty_name(&e.ty)))
    }

    fn binary(&mut self, op: BinOp, l: Expr, r: Expr, line: u32) -> Result<Expr, Error> {
        use BinOp::*;
        // Abstract against concrete: the literal takes the concrete side's scalar type.
        let (mut l, mut r) = (l, r);
        let shift = matches!(op, Shl | Shr);
        if l.ty.is_abstract() && !r.ty.is_abstract() {
            let target = if shift { Type::I32 } else { r.ty.with_scalar(r.ty.scalar().unwrap_or(Scalar::F32)) };
            let target = match target {
                Type::Vector(_, s) => Type::Scalar(s),
                t => t,
            };
            l = self.coerce(l, &target, line)?;
        }
        if r.ty.is_abstract() && !l.ty.is_abstract() {
            let target = if shift {
                Type::U32
            } else {
                Type::Scalar(l.ty.scalar().ok_or_else(|| Error::new(line, "bad operand"))?)
            };
            r = self.coerce(r, &target, line)?;
        }
        if l.ty.is_abstract() && r.ty.is_abstract() {
            // Both abstract: promote an int against a float, then fold.
            if l.ty != r.ty {
                if l.ty == Type::AbstractInt {
                    l = self.make_afloat(l);
                } else {
                    r = self.make_afloat(r);
                }
            }
        }
        let (lt, rt) = (l.ty.clone(), r.ty.clone());
        let is_cmp = matches!(op, Eq | Ne | Lt | Le | Gt | Ge);
        let is_logic = matches!(op, LAnd | LOr);
        let result = if is_logic {
            if lt != Type::BOOL || rt != Type::BOOL {
                return err(line, "`&&` and `||` need bool operands");
            }
            Type::BOOL
        } else if shift {
            let ok = matches!(lt.scalar(), Some(Scalar::I32 | Scalar::U32)) || lt == Type::AbstractInt;
            let rok = matches!(rt, Type::Scalar(Scalar::U32) | Type::AbstractInt)
                || matches!(&rt, Type::Vector(_, Scalar::U32));
            if !ok || !rok || (lt.lanes() != rt.lanes() && rt.lanes() != 1) {
                return err(line, "bad shift operands");
            }
            lt.clone()
        } else if lt == rt {
            let sc = lt.scalar();
            let ok = match op {
                Add | Sub | Mul | Div | Rem => {
                    matches!(sc, Some(Scalar::I32 | Scalar::U32 | Scalar::F32)) || lt.is_abstract()
                }
                And | Or | Xor => {
                    matches!(sc, Some(Scalar::I32 | Scalar::U32 | Scalar::Bool)) || lt == Type::AbstractInt
                }
                Eq | Ne => sc.is_some() || lt.is_abstract(),
                Lt | Le | Gt | Ge => matches!(sc, Some(Scalar::I32 | Scalar::U32 | Scalar::F32)) || lt.is_abstract(),
                _ => false,
            };
            if !ok {
                return err(line, format!("this operator cannot be applied to {}", self.ty_name(&lt)));
            }
            if is_cmp { Type::Scalar(Scalar::Bool).with_lanes(lt.lanes()) } else { lt.clone() }
        } else if matches!(op, Add | Sub | Mul | Div | Rem)
            && lt.scalar().is_some()
            && lt.scalar() == rt.scalar()
            && (lt.lanes() == 1 || rt.lanes() == 1)
        {
            // vector against scalar
            if lt.lanes() > 1 { lt.clone() } else { rt.clone() }
        } else {
            return err(line, format!("cannot combine {} and {}", self.ty_name(&lt), self.ty_name(&rt)));
        };
        if let (ExprKind::Const(a), ExprKind::Const(b)) = (&l.kind, &r.kind)
            && let Some(f) = fold::binary(op, a, b)
        {
            return Ok(lit(result, f));
        }
        Ok(Expr { ty: result, kind: ExprKind::Binary(op, Box::new(l), Box::new(r)) })
    }

    fn make_afloat(&self, e: Expr) -> Expr {
        match e.kind {
            ExprKind::Const(Const::AInt(v)) => lit(Type::AbstractFloat, Const::AFloat(v as f64)),
            _ => e,
        }
    }

    fn member(&mut self, b: Expr, name: &str, line: u32) -> Result<Expr, Error> {
        match &b.ty {
            Type::Struct(i) => {
                let st = &self.m.structs[*i];
                let Some(idx) = st.members.iter().position(|m| m.name == name) else {
                    return err(line, format!("`{}` has no member `{name}`", st.name));
                };
                let ty = st.members[idx].ty.clone();
                if let ExprKind::Const(Const::Composite(v)) = &b.kind {
                    return Ok(lit(ty, v[idx].clone()));
                }
                Ok(Expr { ty, kind: ExprKind::Member(Box::new(b), idx as u32) })
            }
            Type::Vector(n, s) => {
                let mut lanes = Vec::new();
                for c in name.chars() {
                    let l = match c {
                        'x' | 'r' => 0,
                        'y' | 'g' => 1,
                        'z' | 'b' => 2,
                        'w' | 'a' => 3,
                        _ => return err(line, format!("bad vector component `{name}`")),
                    };
                    if l >= *n {
                        return err(line, format!("vec{n} has no component `{c}`"));
                    }
                    lanes.push(l);
                }
                if lanes.is_empty() || lanes.len() > 4 {
                    return err(line, format!("bad swizzle `{name}`"));
                }
                let ty = if lanes.len() == 1 { Type::Scalar(*s) } else { Type::Vector(lanes.len() as u8, *s) };
                if let ExprKind::Const(Const::Composite(v)) = &b.kind {
                    let picked: Vec<Const> = lanes.iter().map(|&l| v[l as usize].clone()).collect();
                    return Ok(lit(ty, if picked.len() == 1 { picked[0].clone() } else { Const::Composite(picked) }));
                }
                Ok(Expr { ty, kind: ExprKind::Swizzle(Box::new(b), lanes) })
            }
            other => err(line, format!("{} has no members", self.ty_name(other))),
        }
    }

    fn index(&mut self, b: Expr, i: Expr, line: u32) -> Result<Expr, Error> {
        let i = match i.ty {
            Type::AbstractInt => self.coerce(i, &Type::U32, line).or_else(|_| err(line, "a negative index"))?,
            Type::Scalar(Scalar::I32 | Scalar::U32) => i,
            _ => return err(line, "an index must be an i32 or u32"),
        };
        let elem = match &b.ty {
            Type::Array(e, _) => (**e).clone(),
            Type::Vector(_, s) => Type::Scalar(*s),
            other => return err(line, format!("{} cannot be indexed", self.ty_name(other))),
        };
        if let (ExprKind::Const(Const::Composite(v)), ExprKind::Const(c)) = (&b.kind, &i.kind) {
            let n = match c {
                Const::U32(n) => *n as usize,
                Const::I32(n) if *n >= 0 => *n as usize,
                _ => usize::MAX,
            };
            if n < v.len() {
                return Ok(lit(elem, v[n].clone()));
            }
            return err(line, "constant index out of range");
        }
        Ok(Expr { ty: elem, kind: ExprKind::Index(Box::new(b), Box::new(i)) })
    }

    /// ---- calls and constructors ----
    fn call(
        &mut self,
        name: &str,
        targs: Option<&[ast::TypeArg]>,
        args: &[ast::Expr],
        line: u32,
    ) -> Result<Expr, Error> {
        // Constructors and conversions.
        let te = |n: &str, a: Option<&[ast::TypeArg]>| ast::TypeExpr {
            name: n.to_string(),
            args: a.map(|a| a.to_vec()).unwrap_or_default(),
            line,
        };
        match name {
            "f32" | "i32" | "u32" | "bool" => {
                let ty = self.resolve_type(&te(name, None))?;
                return self.convert_call(&ty, args, line);
            }
            "vec2" | "vec3" | "vec4" => {
                let n: u8 = name[3..].parse().unwrap();
                if targs.is_some() {
                    let ty = self.resolve_type(&te(name, targs))?;
                    return self.construct(&ty, args, line);
                }
                let vals = args.iter().map(|a| self.expr(a)).collect::<Result<Vec<_>, _>>()?;
                let s = vals
                    .iter()
                    .find_map(|v| v.ty.scalar())
                    .or(if vals.iter().any(|v| v.ty == Type::AbstractFloat) {
                        Some(Scalar::F32)
                    } else {
                        Some(Scalar::I32)
                    })
                    .unwrap();
                return self.construct_vals(&Type::Vector(n, s), vals, line);
            }
            "array" => {
                if targs.is_some() {
                    let ty = self.resolve_type(&te(name, targs))?;
                    return self.construct(&ty, args, line);
                }
                let vals = args.iter().map(|a| self.expr(a)).collect::<Result<Vec<_>, _>>()?;
                let first = vals.first().ok_or_else(|| Error::new(line, "an array needs elements"))?;
                let elem = concrete_of(&first.ty);
                return self.construct_vals(&Type::Array(Box::new(elem), Some(vals.len() as u32)), vals, line);
            }
            _ => {}
        }
        if targs.is_none() {
            if let Some(&i) = self.structs.get(name) {
                return self.construct(&Type::Struct(i), args, line);
            }
            if let Some(t) = self.aliases.get(name).cloned() {
                return self.construct(&t, args, line);
            }
        }
        if name == "bitcast" {
            return self.bitcast(targs, args, line);
        }
        if let Some(&f) = self.fns.get(name) {
            let params = self.m.functions[f].params.clone();
            let ret = self.m.functions[f].ret.clone();
            if params.len() != args.len() {
                return err(line, format!("`{name}` takes {} arguments", params.len()));
            }
            let mut vals = Vec::new();
            for (a, p) in args.iter().zip(&params) {
                let v = self.expr(a)?;
                vals.push(self.coerce(v, p, line)?);
            }
            return Ok(Expr { ty: ret.unwrap_or(Type::U32), kind: ExprKind::Call(f, vals) });
        }
        self.builtin(name, args, line)
    }

    fn convert_call(&mut self, ty: &Type, args: &[ast::Expr], line: u32) -> Result<Expr, Error> {
        let Type::Scalar(s) = ty else { unreachable!() };
        if args.len() != 1 {
            return err(line, "a conversion takes one argument");
        }
        let v = self.expr(&args[0])?;
        if &v.ty == ty {
            return Ok(v);
        }
        let ok = matches!(v.ty, Type::Scalar(_) | Type::AbstractInt | Type::AbstractFloat);
        if !ok {
            return err(line, format!("cannot convert {} to {}", self.ty_name(&v.ty), self.ty_name(ty)));
        }
        if let ExprKind::Const(c) = &v.kind {
            return match fold::convert(c, *s) {
                Some(f) => Ok(lit(ty.clone(), f)),
                None => err(line, "the constant does not fit"),
            };
        }
        Ok(Expr { ty: ty.clone(), kind: ExprKind::Convert(Box::new(v)) })
    }

    fn construct(&mut self, ty: &Type, args: &[ast::Expr], line: u32) -> Result<Expr, Error> {
        let vals = args.iter().map(|a| self.expr(a)).collect::<Result<Vec<_>, _>>()?;
        self.construct_vals(ty, vals, line)
    }

    fn construct_vals(&mut self, ty: &Type, vals: Vec<Expr>, line: u32) -> Result<Expr, Error> {
        match ty {
            Type::Vector(n, s) => {
                if vals.len() == 1 {
                    let v = &vals[0];
                    // A vector of another scalar type converts element-wise.
                    if let Type::Vector(m, vs) = &v.ty
                        && m == n
                        && vs != s
                    {
                        return Ok(Expr {
                            ty: ty.clone(),
                            kind: ExprKind::Convert(Box::new(vals.into_iter().next().unwrap())),
                        });
                    }
                }
                let target = Type::Scalar(*s);
                let mut parts = Vec::new();
                let mut lanes = 0u8;
                for v in vals {
                    let v = if v.ty.is_abstract() { self.coerce(v, &target, line)? } else { v };
                    if v.ty.scalar() != Some(*s) {
                        return err(line, format!("vec{n} element of the wrong type {}", self.ty_name(&v.ty)));
                    }
                    lanes += v.ty.lanes();
                    parts.push(v);
                }
                let splat = parts.len() == 1 && lanes == 1;
                if !(lanes == *n || splat) {
                    return err(line, format!("vec{n} needs {n} components, got {lanes}"));
                }
                if parts.iter().all(|p| matches!(p.kind, ExprKind::Const(_))) {
                    let mut flat = Vec::new();
                    for p in &parts {
                        if let ExprKind::Const(c) = &p.kind {
                            match c {
                                Const::Composite(v) => flat.extend(v.iter().cloned()),
                                c => flat.push(c.clone()),
                            }
                        }
                    }
                    if splat {
                        flat = vec![flat[0].clone(); *n as usize];
                    }
                    return Ok(lit(ty.clone(), Const::Composite(flat)));
                }
                Ok(Expr { ty: ty.clone(), kind: ExprKind::Construct(parts) })
            }
            Type::Array(elem, len) => {
                let n = len.ok_or_else(|| Error::new(line, "an array constructor needs a length"))?;
                if vals.len() != n as usize {
                    return err(line, format!("array<_, {n}> needs {n} elements, got {}", vals.len()));
                }
                let mut parts = Vec::new();
                for v in vals {
                    parts.push(self.coerce(v, elem, line)?);
                }
                self.fold_composite(ty, parts)
            }
            Type::Struct(i) => {
                let members: Vec<Type> = self.m.structs[*i].members.iter().map(|m| m.ty.clone()).collect();
                if vals.len() != members.len() {
                    return err(line, format!("`{}` needs {} members", self.m.structs[*i].name, members.len()));
                }
                let mut parts = Vec::new();
                for (v, t) in vals.into_iter().zip(&members) {
                    parts.push(self.coerce(v, t, line)?);
                }
                self.fold_composite(ty, parts)
            }
            Type::Scalar(_) => {
                if vals.len() == 1 {
                    return self.coerce(vals.into_iter().next().unwrap(), ty, line);
                }
                err(line, "bad scalar constructor")
            }
            _ => err(line, "this type has no constructor"),
        }
    }

    fn fold_composite(&self, ty: &Type, parts: Vec<Expr>) -> Result<Expr, Error> {
        if parts.iter().all(|p| matches!(p.kind, ExprKind::Const(_))) {
            let c = parts
                .iter()
                .map(|p| if let ExprKind::Const(c) = &p.kind { c.clone() } else { unreachable!() })
                .collect();
            return Ok(lit(ty.clone(), Const::Composite(c)));
        }
        Ok(Expr { ty: ty.clone(), kind: ExprKind::Construct(parts) })
    }

    fn bitcast(&mut self, targs: Option<&[ast::TypeArg]>, args: &[ast::Expr], line: u32) -> Result<Expr, Error> {
        let Some([ast::TypeArg::Type(t)]) = targs else { return err(line, "bitcast needs one type argument") };
        let to = self.resolve_type(t)?;
        if args.len() != 1 {
            return err(line, "bitcast takes one argument");
        }
        let v = self.expr(&args[0])?;
        let v = self.concretize_for_bitcast(v, &to, line)?;
        if v.ty.lanes() != to.lanes()
            || v.ty.scalar().is_none()
            || to.scalar().is_none()
            || v.ty.scalar() == Some(Scalar::Bool)
            || to.scalar() == Some(Scalar::Bool)
        {
            return err(line, "bad bitcast");
        }
        if v.ty == to {
            return Ok(v);
        }
        Ok(Expr { ty: to, kind: ExprKind::Bitcast(Box::new(v)) })
    }

    fn concretize_for_bitcast(&self, v: Expr, to: &Type, line: u32) -> Result<Expr, Error> {
        match v.ty {
            Type::AbstractInt => self.coerce(v, &Type::U32, line),
            Type::AbstractFloat => self.coerce(v, &Type::F32, line),
            _ => {
                let _ = to;
                Ok(v)
            }
        }
    }

    fn builtin(&mut self, name: &str, args: &[ast::Expr], line: u32) -> Result<Expr, Error> {
        use Builtin as B;
        let b = match name {
            "abs" => B::Abs,
            "acos" => B::Acos,
            "asin" => B::Asin,
            "atan" => B::Atan,
            "atan2" => B::Atan2,
            "ceil" => B::Ceil,
            "cos" => B::Cos,
            "cosh" => B::Cosh,
            "exp" => B::Exp,
            "exp2" => B::Exp2,
            "floor" => B::Floor,
            "fract" => B::Fract,
            "inverseSqrt" => B::InverseSqrt,
            "log" => B::Log,
            "log2" => B::Log2,
            "round" => B::Round,
            "sign" => B::Sign,
            "sin" => B::Sin,
            "sinh" => B::Sinh,
            "sqrt" => B::Sqrt,
            "tan" => B::Tan,
            "tanh" => B::Tanh,
            "trunc" => B::Trunc,
            "saturate" => B::Saturate,
            "pow" => B::Pow,
            "step" => B::Step,
            "max" => B::Max,
            "min" => B::Min,
            "clamp" => B::Clamp,
            "mix" => B::Mix,
            "fma" => B::Fma,
            "smoothstep" => B::Smoothstep,
            "dot" => B::Dot,
            "length" => B::Length,
            "distance" => B::Distance,
            "normalize" => B::Normalize,
            "cross" => B::Cross,
            "countOneBits" => B::CountOneBits,
            "countLeadingZeros" => B::CountLeadingZeros,
            "countTrailingZeros" => B::CountTrailingZeros,
            "reverseBits" => B::ReverseBits,
            "firstLeadingBit" => B::FirstLeadingBit,
            "firstTrailingBit" => B::FirstTrailingBit,
            "extractBits" => B::ExtractBits,
            "insertBits" => B::InsertBits,
            "select" => B::Select,
            "all" => B::All,
            "any" => B::Any,
            "pack2x16float" => B::Pack2x16Float,
            "unpack2x16float" => B::Unpack2x16Float,
            "arrayLength" => B::ArrayLength,
            "workgroupBarrier" => B::WorkgroupBarrier,
            "storageBarrier" => B::StorageBarrier,
            "atomicLoad" => B::AtomicLoad,
            "atomicStore" => B::AtomicStore,
            "atomicAdd" => B::AtomicAdd,
            "atomicSub" => B::AtomicSub,
            "atomicMax" => B::AtomicMax,
            "atomicMin" => B::AtomicMin,
            "atomicAnd" => B::AtomicAnd,
            "atomicOr" => B::AtomicOr,
            "atomicXor" => B::AtomicXor,
            "atomicExchange" => B::AtomicExchange,
            _ => return err(line, format!("unknown function `{name}`")),
        };
        let mut vals = args.iter().map(|a| self.expr(a)).collect::<Result<Vec<_>, _>>()?;
        let want = |n: usize| -> Result<(), Error> {
            if vals.len() == n { Ok(()) } else { err(line, format!("`{name}` takes {n} arguments")) }
        };
        let float_like = |t: &Type| matches!(t.scalar(), Some(Scalar::F32));
        let int_like = |t: &Type| matches!(t.scalar(), Some(Scalar::I32 | Scalar::U32));
        // Make every argument one concrete type: an abstract literal follows the concrete argument, else f32 or i32.
        let unify = |this: &Sema, vals: &mut Vec<Expr>, float_default: bool| -> Result<(), Error> {
            let concrete = vals.iter().find(|v| !v.ty.is_abstract()).map(|v| v.ty.clone());
            let target = match concrete {
                Some(t) => Type::Scalar(t.scalar().ok_or_else(|| Error::new(line, "bad argument"))?),
                None if float_default || vals.iter().any(|v| v.ty == Type::AbstractFloat) => Type::F32,
                None => Type::I32,
            };
            for v in vals.iter_mut() {
                if v.ty.is_abstract() {
                    let taken = std::mem::replace(v, lit(Type::BOOL, Const::Bool(false)));
                    *v = this.coerce(taken, &target, line)?;
                }
            }
            Ok(())
        };
        match b {
            B::Abs
            | B::Sign
            | B::Acos
            | B::Asin
            | B::Atan
            | B::Ceil
            | B::Cos
            | B::Cosh
            | B::Exp
            | B::Exp2
            | B::Floor
            | B::Fract
            | B::InverseSqrt
            | B::Log
            | B::Log2
            | B::Round
            | B::Sin
            | B::Sinh
            | B::Sqrt
            | B::Tan
            | B::Tanh
            | B::Trunc
            | B::Saturate
            | B::Normalize => {
                want(1)?;
                unify(self, &mut vals, !matches!(b, B::Abs | B::Sign))?;
                let t = vals[0].ty.clone();
                let ok = if matches!(b, B::Abs) {
                    float_like(&t) || int_like(&t)
                } else if matches!(b, B::Sign) {
                    float_like(&t) || t.scalar() == Some(Scalar::I32)
                } else {
                    float_like(&t)
                };
                if !ok || (matches!(b, B::Normalize) && t.lanes() < 2) {
                    return err(line, format!("`{name}` cannot take {}", self.ty_name(&t)));
                }
                self.finish_builtin(b, vals, t)
            }
            B::Atan2 | B::Pow | B::Step | B::Distance | B::Dot | B::Cross | B::Max | B::Min => {
                want(2)?;
                unify(self, &mut vals, !matches!(b, B::Max | B::Min | B::Dot))?;
                let t = vals[0].ty.clone();
                if vals[1].ty != t {
                    return err(line, format!("`{name}` needs two arguments of one type"));
                }
                let ok = match b {
                    B::Max | B::Min => float_like(&t) || int_like(&t),
                    B::Dot => (float_like(&t) || int_like(&t)) && t.lanes() >= 2,
                    B::Cross => t == Type::Vector(3, Scalar::F32),
                    B::Distance => float_like(&t),
                    _ => float_like(&t),
                };
                if !ok {
                    return err(line, format!("`{name}` cannot take {}", self.ty_name(&t)));
                }
                let r = match b {
                    B::Dot => Type::Scalar(t.scalar().unwrap()),
                    B::Distance => Type::F32,
                    _ => t,
                };
                self.finish_builtin(b, vals, r)
            }
            B::Length => {
                want(1)?;
                unify(self, &mut vals, true)?;
                let t = vals[0].ty.clone();
                if !float_like(&t) {
                    return err(line, "`length` needs floats");
                }
                self.finish_builtin(b, vals, Type::F32)
            }
            B::Clamp | B::Mix | B::Fma | B::Smoothstep => {
                want(3)?;
                unify(self, &mut vals, !matches!(b, B::Clamp))?;
                let t = vals[0].ty.clone();
                let third_scalar = matches!(b, B::Mix)
                    && vals[2].ty == Type::Scalar(t.scalar().unwrap_or(Scalar::F32))
                    && t.lanes() > 1;
                if vals[1].ty != t || (vals[2].ty != t && !third_scalar) {
                    return err(line, format!("`{name}` needs arguments of one type"));
                }
                let ok = if matches!(b, B::Clamp) { float_like(&t) || int_like(&t) } else { float_like(&t) };
                if !ok {
                    return err(line, format!("`{name}` cannot take {}", self.ty_name(&t)));
                }
                self.finish_builtin(b, vals, t)
            }
            B::CountOneBits
            | B::CountLeadingZeros
            | B::CountTrailingZeros
            | B::ReverseBits
            | B::FirstLeadingBit
            | B::FirstTrailingBit => {
                want(1)?;
                if vals[0].ty == Type::AbstractInt {
                    let v = vals.remove(0);
                    vals.push(self.coerce(v, &Type::U32, line)?);
                }
                let t = vals[0].ty.clone();
                if !int_like(&t) {
                    return err(line, format!("`{name}` needs integers"));
                }
                self.finish_builtin(b, vals, t)
            }
            B::ExtractBits | B::InsertBits => {
                let n = if matches!(b, B::ExtractBits) { 3 } else { 4 };
                want(n)?;
                let t = self.concretize(vals[0].clone(), line)?.ty;
                let t = if t == Type::I32 && matches!(args[0].kind, A::Int(_, Suffix::None)) { Type::U32 } else { t };
                vals[0] = self.coerce(vals[0].clone(), &t, line)?;
                if matches!(b, B::InsertBits) {
                    vals[1] = self.coerce(vals[1].clone(), &t, line)?;
                }
                #[allow(clippy::needless_range_loop)]
                for k in n - 2..n {
                    vals[k] = self.coerce(vals[k].clone(), &Type::U32, line)?;
                }
                if !int_like(&t) {
                    return err(line, format!("`{name}` needs integers"));
                }
                self.finish_builtin(b, vals, t)
            }
            B::Select => {
                want(3)?;
                let mut pair = vec![vals[0].clone(), vals[1].clone()];
                unify(self, &mut pair, false)?;
                let t = pair[0].ty.clone();
                if pair[1].ty != t {
                    return err(line, "`select` needs two values of one type");
                }
                let c = &vals[2];
                if c.ty.scalar() != Some(Scalar::Bool)
                    || (c.ty.lanes() != 1 && c.ty.lanes() != t.lanes())
                    || (c.ty.lanes() == 1 && t.lanes() != 1)
                {
                    return err(line, "`select` needs a bool condition");
                }
                vals = vec![pair.remove(0), pair.remove(0), vals.remove(2)];
                self.finish_builtin(b, vals, t)
            }
            B::All | B::Any => {
                want(1)?;
                if vals[0].ty.scalar() != Some(Scalar::Bool) {
                    return err(line, format!("`{name}` needs bools"));
                }
                self.finish_builtin(b, vals, Type::BOOL)
            }
            B::Pack2x16Float => {
                want(1)?;
                if vals[0].ty != Type::Vector(2, Scalar::F32) {
                    return err(line, "`pack2x16float` needs a vec2<f32>");
                }
                self.finish_builtin(b, vals, Type::U32)
            }
            B::Unpack2x16Float => {
                want(1)?;
                let v = vals.remove(0);
                let v = self.coerce(v, &Type::U32, line)?;
                self.finish_builtin(b, vec![v], Type::Vector(2, Scalar::F32))
            }
            B::ArrayLength => {
                want(1)?;
                if !matches!(vals[0].ty, Type::Array(_, None)) {
                    return err(line, "`arrayLength` needs a runtime-sized array");
                }
                self.finish_builtin(b, vals, Type::U32)
            }
            B::WorkgroupBarrier | B::StorageBarrier => {
                want(0)?;
                self.finish_builtin(b, vals, Type::U32)
            }
            B::AtomicLoad
            | B::AtomicStore
            | B::AtomicAdd
            | B::AtomicSub
            | B::AtomicMax
            | B::AtomicMin
            | B::AtomicAnd
            | B::AtomicOr
            | B::AtomicXor
            | B::AtomicExchange => {
                let store = matches!(b, B::AtomicStore);
                want(if matches!(b, B::AtomicLoad) { 1 } else { 2 })?;
                let Type::Atomic(s) = vals[0].ty else { return err(line, format!("`{name}` needs an atomic")) };
                if vals.len() == 2 {
                    let v = vals.remove(1);
                    vals.push(self.coerce(v, &Type::Scalar(s), line)?);
                }
                self.finish_builtin(b, vals, if store { Type::U32 } else { Type::Scalar(s) })
            }
        }
    }

    /// Folds a few pure builtins over constants (enough for `const` initializers) and builds the node otherwise.
    fn finish_builtin(&self, b: Builtin, vals: Vec<Expr>, ty: Type) -> Result<Expr, Error> {
        if vals.iter().all(|v| matches!(&v.kind, ExprKind::Const(Const::F32(_)))) && ty == Type::F32 {
            let f: Vec<f32> = vals
                .iter()
                .filter_map(|v| if let ExprKind::Const(Const::F32(x)) = &v.kind { Some(*x) } else { None })
                .collect();
            let r = match (b, f.as_slice()) {
                (Builtin::Sqrt, [x]) => Some(x.sqrt()),
                (Builtin::Abs, [x]) => Some(x.abs()),
                (Builtin::Exp, [x]) => Some(x.exp()),
                (Builtin::Max, [x, y]) => Some(x.max(*y)),
                (Builtin::Min, [x, y]) => Some(x.min(*y)),
                (Builtin::Floor, [x]) => Some(x.floor()),
                (Builtin::Ceil, [x]) => Some(x.ceil()),
                _ => None,
            };
            if let Some(r) = r {
                return Ok(lit(ty, Const::F32(r)));
            }
        }
        Ok(Expr { ty, kind: ExprKind::Builtin(b, vals) })
    }
}

impl Type {
    fn with_lanes(&self, n: u8) -> Type {
        let s = self.scalar().unwrap_or(Scalar::Bool);
        if n == 1 { Type::Scalar(s) } else { Type::Vector(n, s) }
    }
}

fn concrete_of(t: &Type) -> Type {
    match t {
        Type::AbstractInt => Type::I32,
        Type::AbstractFloat => Type::F32,
        other => other.clone(),
    }
}

fn const_u32(c: &Const) -> Option<u32> {
    match c {
        Const::U32(v) => Some(*v),
        Const::I32(v) if *v >= 0 => Some(*v as u32),
        Const::AInt(v) => u32::try_from(*v).ok(),
        _ => None,
    }
}
