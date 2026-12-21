//! Recursive-descent parser from tokens to the syntax tree. Template lists (`vec3<f32>`, `array<f32, 4>`) are only
//! read where a type is expected and after the few type names that can start a constructor expression.

use super::Error;
use super::ast::*;
use super::lex::{Suffix, Tok, Token};

pub fn parse(tokens: Vec<Token>) -> Result<Vec<Decl>, Error> {
    let mut p = Parser { t: tokens, i: 0 };
    let mut decls = Vec::new();
    while p.peek() != &Tok::End {
        if p.eat(";") {
            continue;
        }
        decls.push(p.decl()?);
    }
    Ok(decls)
}

struct Parser {
    t: Vec<Token>,
    i: usize,
}

/// Type names that open a constructor expression with template arguments.
fn templated(name: &str) -> bool {
    matches!(name, "vec2" | "vec3" | "vec4" | "array" | "mat2x2" | "mat3x3" | "mat4x4" | "atomic" | "ptr" | "bitcast")
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.t[self.i].tok
    }

    fn peek_at(&self, n: usize) -> &Tok {
        &self.t[(self.i + n).min(self.t.len() - 1)].tok
    }

    fn line(&self) -> u32 {
        self.t[self.i].line
    }

    fn err<T>(&self, msg: impl Into<String>) -> Result<T, Error> {
        Err(Error::new(self.line(), msg))
    }

    fn is(&self, p: &str) -> bool {
        matches!(self.peek(), Tok::P(q) if *q == p)
    }

    fn eat(&mut self, p: &str) -> bool {
        if self.is(p) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, p: &str) -> Result<(), Error> {
        if self.eat(p) { Ok(()) } else { self.err(format!("expected `{p}`, found {:?}", self.peek())) }
    }

    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Tok::Ident(s) if s == w)
    }

    fn eat_word(&mut self, w: &str) -> bool {
        if self.is_word(w) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn ident(&mut self) -> Result<String, Error> {
        if let Tok::Ident(s) = self.peek() {
            let s = s.clone();
            self.i += 1;
            Ok(s)
        } else {
            self.err(format!("expected a name, found {:?}", self.peek()))
        }
    }

    /// Closes a template list: `>` itself, or the first character of `>>`, `>=` or `>>=`.
    fn close_template(&mut self) -> Result<(), Error> {
        let rest = match self.peek() {
            Tok::P(">") => {
                self.i += 1;
                return Ok(());
            }
            Tok::P(">>") => ">",
            Tok::P(">=") => "=",
            Tok::P(">>=") => ">=",
            other => return self.err(format!("expected `>`, found {other:?}")),
        };
        self.t[self.i].tok = Tok::P(rest);
        Ok(())
    }

    fn attrs(&mut self) -> Result<Vec<Attr>, Error> {
        let mut out = Vec::new();
        while self.eat("@") {
            let name = self.ident()?;
            let mut args = Vec::new();
            if self.eat("(") {
                while !self.is(")") {
                    args.push(self.expr()?);
                    if !self.eat(",") {
                        break;
                    }
                }
                self.expect(")")?;
            }
            out.push(Attr { name, args });
        }
        Ok(out)
    }

    fn type_expr(&mut self) -> Result<TypeExpr, Error> {
        let line = self.line();
        let name = self.ident()?;
        let mut args = Vec::new();
        if self.is("<") {
            self.i += 1;
            loop {
                args.push(self.type_arg()?);
                if !self.eat(",") {
                    break;
                }
                if self.is(">") {
                    break;
                }
            }
            self.close_template()?;
        }
        Ok(TypeExpr { name, args, line })
    }

    /// A template argument: a type name, or an expression (an array length, an access word).
    fn type_arg(&mut self) -> Result<TypeArg, Error> {
        match (self.peek(), self.peek_at(1)) {
            (Tok::Ident(_), Tok::P("<")) => Ok(TypeArg::Type(self.type_expr()?)),
            (Tok::Ident(n), Tok::P(",")) | (Tok::Ident(n), Tok::P(">")) | (Tok::Ident(n), Tok::P(">>"))
                if !matches!(n.as_str(), "true" | "false") =>
            {
                // A bare name is a type (f32) or a named constant (an array length); sema tells them apart.
                Ok(TypeArg::Type(self.type_expr()?))
            }
            _ => Ok(TypeArg::Expr(self.shift_expr_no_template()?)),
        }
    }

    /// A shift-level expression, so a `>` that closes the template list is not read as a comparison.
    fn shift_expr_no_template(&mut self) -> Result<Expr, Error> {
        self.binary(7, false)
    }

    fn decl(&mut self) -> Result<Decl, Error> {
        let attrs = self.attrs()?;
        let line = self.line();
        if self.eat_word("struct") {
            let name = self.ident()?;
            self.expect("{")?;
            let mut members = Vec::new();
            while !self.is("}") {
                let attrs = self.attrs()?;
                let name = self.ident()?;
                self.expect(":")?;
                let ty = self.type_expr()?;
                members.push(Member { name, ty, attrs });
                if !self.eat(",") {
                    break;
                }
            }
            self.expect("}")?;
            return Ok(Decl::Struct { name, members, line });
        }
        if self.eat_word("const") {
            let name = self.ident()?;
            let ty = if self.eat(":") { Some(self.type_expr()?) } else { None };
            self.expect("=")?;
            let init = self.expr()?;
            self.expect(";")?;
            return Ok(Decl::Const { name, ty, init, line });
        }
        if self.eat_word("override") {
            let name = self.ident()?;
            return Ok(Decl::Override { name, line });
        }
        if self.eat_word("alias") {
            let name = self.ident()?;
            self.expect("=")?;
            let ty = self.type_expr()?;
            self.expect(";")?;
            return Ok(Decl::Alias { name, ty });
        }
        if self.eat_word("var") {
            let (mut space, mut access) = (None, None);
            if self.eat("<") {
                space = Some(self.ident()?);
                if self.eat(",") {
                    access = Some(self.ident()?);
                }
                self.close_template()?;
            }
            let name = self.ident()?;
            let ty = if self.eat(":") { Some(self.type_expr()?) } else { None };
            let init = if self.eat("=") { Some(self.expr()?) } else { None };
            self.expect(";")?;
            return Ok(Decl::Var(GlobalVar { name, attrs, space, access, ty, init, line }));
        }
        if self.eat_word("fn") {
            let name = self.ident()?;
            self.expect("(")?;
            let mut params = Vec::new();
            while !self.is(")") {
                let attrs = self.attrs()?;
                let name = self.ident()?;
                self.expect(":")?;
                let ty = self.type_expr()?;
                params.push(Param { name, ty, attrs });
                if !self.eat(",") {
                    break;
                }
            }
            self.expect(")")?;
            let mut ret_attrs = Vec::new();
            let ret = if self.eat("->") {
                ret_attrs = self.attrs()?;
                Some(self.type_expr()?)
            } else {
                None
            };
            let body = self.block()?;
            return Ok(Decl::Fn(FnDecl { name, attrs, params, ret, ret_attrs, body, line }));
        }
        self.err(format!("expected a declaration, found {:?}", self.peek()))
    }

    fn block(&mut self) -> Result<Vec<Stmt>, Error> {
        self.expect("{")?;
        let mut out = Vec::new();
        while !self.is("}") {
            if self.peek() == &Tok::End {
                return self.err("unclosed `{`");
            }
            if self.eat(";") {
                continue;
            }
            out.push(self.stmt()?);
        }
        self.expect("}")?;
        Ok(out)
    }

    fn stmt(&mut self) -> Result<Stmt, Error> {
        let line = self.line();
        let kind = self.stmt_kind()?;
        Ok(Stmt { kind, line })
    }

    fn stmt_kind(&mut self) -> Result<StmtKind, Error> {
        if self.is("{") {
            return Ok(StmtKind::Block(self.block()?));
        }
        if self.eat_word("if") {
            let cond = self.expr()?;
            let then = self.block()?;
            let els = if self.eat_word("else") {
                if self.is_word("if") {
                    let line = self.line();
                    let inner = self.stmt_kind()?;
                    Some(vec![Stmt { kind: inner, line }])
                } else {
                    Some(self.block()?)
                }
            } else {
                None
            };
            return Ok(StmtKind::If { cond, then, els });
        }
        if self.eat_word("for") {
            self.expect("(")?;
            let init = if self.is(";") { None } else { Some(Box::new(self.simple_stmt()?)) };
            self.expect(";")?;
            let cond = if self.is(";") { None } else { Some(self.expr()?) };
            self.expect(";")?;
            let step = if self.is(")") { None } else { Some(Box::new(self.simple_stmt()?)) };
            self.expect(")")?;
            let body = self.block()?;
            return Ok(StmtKind::For { init, cond, step, body });
        }
        if self.eat_word("while") {
            let cond = self.expr()?;
            let body = self.block()?;
            return Ok(StmtKind::While { cond, body });
        }
        if self.eat_word("loop") {
            self.expect("{")?;
            let mut body = Vec::new();
            let mut continuing = Vec::new();
            let mut break_if = None;
            while !self.is("}") {
                if self.eat_word("continuing") {
                    self.expect("{")?;
                    while !self.is("}") {
                        if self.eat_word("break") {
                            if !self.eat_word("if") {
                                return self.err("`break` inside `continuing` must be `break if`");
                            }
                            break_if = Some(self.expr()?);
                            self.expect(";")?;
                        } else {
                            continuing.push(self.stmt()?);
                        }
                    }
                    self.expect("}")?;
                } else if self.eat(";") {
                } else {
                    body.push(self.stmt()?);
                }
            }
            self.expect("}")?;
            return Ok(StmtKind::Loop { body, continuing, break_if });
        }
        if self.eat_word("switch") {
            let value = self.expr()?;
            self.expect("{")?;
            let mut cases = Vec::new();
            while !self.is("}") {
                let mut selectors = Vec::new();
                if self.eat_word("default") {
                    selectors.push(None);
                } else if self.eat_word("case") {
                    loop {
                        if self.eat_word("default") {
                            selectors.push(None);
                        } else {
                            selectors.push(Some(self.expr()?));
                        }
                        if !self.eat(",") || self.is(":") || self.is("{") {
                            break;
                        }
                    }
                } else {
                    return self.err("expected `case` or `default`");
                }
                self.eat(":");
                let body = self.block()?;
                cases.push(Case { selectors, body });
            }
            self.expect("}")?;
            return Ok(StmtKind::Switch { value, cases });
        }
        if self.eat_word("break") {
            self.expect(";")?;
            return Ok(StmtKind::Break);
        }
        if self.eat_word("continue") {
            self.expect(";")?;
            return Ok(StmtKind::Continue);
        }
        if self.eat_word("return") {
            let value = if self.is(";") { None } else { Some(self.expr()?) };
            self.expect(";")?;
            return Ok(StmtKind::Return(value));
        }
        if self.eat_word("discard") {
            self.expect(";")?;
            return Ok(StmtKind::Discard);
        }
        let s = self.simple_stmt()?;
        self.expect(";")?;
        Ok(s.kind)
    }

    /// A statement that ends in `;`: declarations, assignments, increments and calls (also the parts of a `for` header).
    fn simple_stmt(&mut self) -> Result<Stmt, Error> {
        let line = self.line();
        let kind = if self.eat_word("let") {
            let name = self.ident()?;
            let ty = if self.eat(":") { Some(self.type_expr()?) } else { None };
            self.expect("=")?;
            StmtKind::Let { name, ty, init: self.expr()? }
        } else if self.eat_word("const") {
            let name = self.ident()?;
            let ty = if self.eat(":") { Some(self.type_expr()?) } else { None };
            self.expect("=")?;
            StmtKind::Const { name, ty, init: self.expr()? }
        } else if self.eat_word("var") {
            // Function-scope `var<function>` is allowed and means the same as `var`.
            if self.eat("<") {
                self.ident()?;
                self.close_template()?;
            }
            let name = self.ident()?;
            let ty = if self.eat(":") { Some(self.type_expr()?) } else { None };
            let init = if self.eat("=") { Some(self.expr()?) } else { None };
            StmtKind::Var { name, ty, init }
        } else if self.is("_") && matches!(self.peek_at(1), Tok::P("=")) {
            self.i += 2;
            StmtKind::Assign { target: None, op: None, value: self.expr()? }
        } else {
            let lhs = self.expr()?;
            if self.eat("++") {
                StmtKind::Step { target: lhs, up: true }
            } else if self.eat("--") {
                StmtKind::Step { target: lhs, up: false }
            } else {
                let op = match self.peek() {
                    Tok::P("=") => Some(None),
                    Tok::P("+=") => Some(Some(BinOp::Add)),
                    Tok::P("-=") => Some(Some(BinOp::Sub)),
                    Tok::P("*=") => Some(Some(BinOp::Mul)),
                    Tok::P("/=") => Some(Some(BinOp::Div)),
                    Tok::P("%=") => Some(Some(BinOp::Rem)),
                    Tok::P("&=") => Some(Some(BinOp::And)),
                    Tok::P("|=") => Some(Some(BinOp::Or)),
                    Tok::P("^=") => Some(Some(BinOp::Xor)),
                    Tok::P("<<=") => Some(Some(BinOp::Shl)),
                    Tok::P(">>=") => Some(Some(BinOp::Shr)),
                    _ => None,
                };
                match op {
                    Some(op) => {
                        self.i += 1;
                        StmtKind::Assign { target: Some(lhs), op, value: self.expr()? }
                    }
                    None => StmtKind::Call(lhs),
                }
            }
        };
        Ok(Stmt { kind, line })
    }

    pub fn expr(&mut self) -> Result<Expr, Error> {
        self.binary(1, true)
    }

    /// Precedence climbing. Levels: 1 `||`, 2 `&&`, 3 `|`, 4 `^`, 5 `&`, 6 comparisons, 7 shifts, 8 `+ -`, 9 `* / %`.
    /// With `compare` false the comparison and logical levels are skipped (inside template lists).
    fn binary(&mut self, min: u8, compare: bool) -> Result<Expr, Error> {
        let mut lhs = self.unary()?;
        loop {
            let (op, level) = match self.peek() {
                Tok::P("||") if compare => (BinOp::LOr, 1),
                Tok::P("&&") if compare => (BinOp::LAnd, 2),
                Tok::P("|") if compare => (BinOp::Or, 3),
                Tok::P("^") if compare => (BinOp::Xor, 4),
                Tok::P("&") if compare => (BinOp::And, 5),
                Tok::P("==") if compare => (BinOp::Eq, 6),
                Tok::P("!=") if compare => (BinOp::Ne, 6),
                Tok::P("<") if compare => (BinOp::Lt, 6),
                Tok::P("<=") if compare => (BinOp::Le, 6),
                Tok::P(">") if compare => (BinOp::Gt, 6),
                Tok::P(">=") if compare => (BinOp::Ge, 6),
                Tok::P("<<") => (BinOp::Shl, 7),
                Tok::P(">>") if compare => (BinOp::Shr, 7),
                Tok::P("+") => (BinOp::Add, 8),
                Tok::P("-") => (BinOp::Sub, 8),
                Tok::P("*") => (BinOp::Mul, 9),
                Tok::P("/") => (BinOp::Div, 9),
                Tok::P("%") => (BinOp::Rem, 9),
                _ => break,
            };
            if level < min {
                break;
            }
            let line = self.line();
            self.i += 1;
            let rhs = self.binary(level + 1, compare)?;
            lhs = Expr { kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), line };
        }
        Ok(lhs)
    }

    fn unary(&mut self) -> Result<Expr, Error> {
        let line = self.line();
        let op = match self.peek() {
            Tok::P("-") => Some(UnOp::Neg),
            Tok::P("!") => Some(UnOp::Not),
            Tok::P("~") => Some(UnOp::BitNot),
            Tok::P("&") => Some(UnOp::AddrOf),
            Tok::P("*") => Some(UnOp::Deref),
            _ => None,
        };
        if let Some(op) = op {
            self.i += 1;
            let inner = self.unary()?;
            // A negated literal is one literal (so -2147483648i is representable).
            return Ok(match (op, &inner.kind) {
                (UnOp::Neg, ExprKind::Float(v, s)) => Expr { kind: ExprKind::Float(-v, *s), line },
                _ => Expr { kind: ExprKind::Unary(op, Box::new(inner)), line },
            });
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr, Error> {
        let mut e = self.primary()?;
        loop {
            let line = self.line();
            if self.eat(".") {
                let name = self.ident()?;
                e = Expr { kind: ExprKind::Member(Box::new(e), name), line };
            } else if self.eat("[") {
                let idx = self.expr()?;
                self.expect("]")?;
                e = Expr { kind: ExprKind::Index(Box::new(e), Box::new(idx)), line };
            } else {
                break;
            }
        }
        Ok(e)
    }

    fn primary(&mut self) -> Result<Expr, Error> {
        let line = self.line();
        match self.peek().clone() {
            Tok::Int(v, s) => {
                self.i += 1;
                Ok(Expr { kind: ExprKind::Int(v, s), line })
            }
            Tok::Float(v, s) => {
                self.i += 1;
                Ok(Expr { kind: ExprKind::Float(v, s), line })
            }
            Tok::P("(") => {
                self.i += 1;
                let e = self.expr()?;
                self.expect(")")?;
                Ok(e)
            }
            Tok::Ident(name) => {
                self.i += 1;
                match name.as_str() {
                    "true" => return Ok(Expr { kind: ExprKind::Bool(true), line }),
                    "false" => return Ok(Expr { kind: ExprKind::Bool(false), line }),
                    _ => {}
                }
                let mut targs = None;
                if templated(&name) && self.is("<") {
                    self.i += 1;
                    let mut list = Vec::new();
                    loop {
                        list.push(self.type_arg()?);
                        if !self.eat(",") || self.is(">") {
                            break;
                        }
                    }
                    self.close_template()?;
                    targs = Some(list);
                }
                if self.eat("(") {
                    let mut args = Vec::new();
                    while !self.is(")") {
                        args.push(self.expr()?);
                        if !self.eat(",") {
                            break;
                        }
                    }
                    self.expect(")")?;
                    return Ok(Expr { kind: ExprKind::Call { name, targs, args }, line });
                }
                if targs.is_some() {
                    return self.err("a type used as a value");
                }
                Ok(Expr { kind: ExprKind::Ident(name), line })
            }
            other => self.err(format!("expected an expression, found {other:?}")),
        }
    }
}

#[allow(dead_code)]
fn _suffix_is_used(_: Suffix) {}
