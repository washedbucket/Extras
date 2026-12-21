//! The syntax tree the parser builds from WGSL text, before any type is known.

use super::lex::Suffix;

#[derive(Clone, Debug)]
pub struct TypeExpr {
    pub name: String,
    pub args: Vec<TypeArg>,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub enum TypeArg {
    Type(TypeExpr),
    Expr(Expr),
}

#[derive(Clone, Debug)]
pub struct Attr {
    pub name: String,
    pub args: Vec<Expr>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
    /// `&x`: only accepted as the argument of `arrayLength` and atomic builtins.
    AddrOf,
    Deref,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    LAnd,
    LOr,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Int(u64, Suffix),
    Float(f64, Suffix),
    Bool(bool),
    Ident(String),
    /// A call or constructor; `targs` are the template arguments of `vec3<f32>(..)` and `array<T, N>(..)`.
    Call {
        name: String,
        targs: Option<Vec<TypeArg>>,
        args: Vec<Expr>,
    },
    Member(Box<Expr>, String),
    Index(Box<Expr>, Box<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct Case {
    /// None is `default`; `default` may also appear among the selectors of a case (`case 1, default:`).
    pub selectors: Vec<Option<Expr>>,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    Let {
        name: String,
        ty: Option<TypeExpr>,
        init: Expr,
    },
    Const {
        name: String,
        ty: Option<TypeExpr>,
        init: Expr,
    },
    Var {
        name: String,
        ty: Option<TypeExpr>,
        init: Option<Expr>,
    },
    /// `target op= value`; `op` is None for plain assignment. `_ = value` has no target.
    Assign {
        target: Option<Expr>,
        op: Option<BinOp>,
        value: Expr,
    },
    /// `x++` and `x--`
    Step {
        target: Expr,
        up: bool,
    },
    If {
        cond: Expr,
        then: Vec<Stmt>,
        els: Option<Vec<Stmt>>,
    },
    For {
        init: Option<Box<Stmt>>,
        cond: Option<Expr>,
        step: Option<Box<Stmt>>,
        body: Vec<Stmt>,
    },
    While {
        cond: Expr,
        body: Vec<Stmt>,
    },
    Loop {
        body: Vec<Stmt>,
        continuing: Vec<Stmt>,
        break_if: Option<Expr>,
    },
    Switch {
        value: Expr,
        cases: Vec<Case>,
    },
    Break,
    Continue,
    Return(Option<Expr>),
    Discard,
    Call(Expr),
    Block(Vec<Stmt>),
}

#[derive(Clone, Debug)]
pub struct Member {
    pub name: String,
    pub ty: TypeExpr,
    pub attrs: Vec<Attr>,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub ty: TypeExpr,
    pub attrs: Vec<Attr>,
}

#[derive(Clone, Debug)]
pub struct FnDecl {
    pub name: String,
    pub attrs: Vec<Attr>,
    pub params: Vec<Param>,
    pub ret: Option<TypeExpr>,
    pub ret_attrs: Vec<Attr>,
    pub body: Vec<Stmt>,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub struct GlobalVar {
    pub name: String,
    pub attrs: Vec<Attr>,
    /// `var<storage, read_write>`: the space and the optional access.
    pub space: Option<String>,
    pub access: Option<String>,
    pub ty: Option<TypeExpr>,
    pub init: Option<Expr>,
    pub line: u32,
}

#[derive(Clone, Debug)]
pub enum Decl {
    Struct { name: String, members: Vec<Member>, line: u32 },
    Const { name: String, ty: Option<TypeExpr>, init: Expr, line: u32 },
    Override { name: String, line: u32 },
    Alias { name: String, ty: TypeExpr },
    Var(GlobalVar),
    Fn(FnDecl),
}
