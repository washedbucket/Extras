//! The typed module the checker produces: every expression knows its type, names are resolved to indices, `for` and
//! `while` are loops, compound assignments are plain ones, and constants are folded.

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Scalar {
    Bool,
    I32,
    U32,
    F32,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Type {
    Scalar(Scalar),
    Vector(u8, Scalar),
    Array(Box<Type>, Option<u32>),
    Struct(usize),
    Atomic(Scalar),
    /// Only inside constant expressions; `concretize` turns them into i32 and f32.
    AbstractInt,
    AbstractFloat,
}

impl Type {
    pub const BOOL: Type = Type::Scalar(Scalar::Bool);
    pub const I32: Type = Type::Scalar(Scalar::I32);
    pub const U32: Type = Type::Scalar(Scalar::U32);
    pub const F32: Type = Type::Scalar(Scalar::F32);

    pub fn is_abstract(&self) -> bool {
        matches!(self, Type::AbstractInt | Type::AbstractFloat)
    }

    /// The scalar of a scalar or vector type.
    pub fn scalar(&self) -> Option<Scalar> {
        match self {
            Type::Scalar(s) | Type::Vector(_, s) => Some(*s),
            _ => None,
        }
    }

    /// Lanes of a scalar (1) or vector.
    pub fn lanes(&self) -> u8 {
        match self {
            Type::Vector(n, _) => *n,
            _ => 1,
        }
    }

    /// The same shape (scalar or vector) over another scalar.
    pub fn with_scalar(&self, s: Scalar) -> Type {
        match self {
            Type::Vector(n, _) => Type::Vector(*n, s),
            _ => Type::Scalar(s),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Const {
    Bool(bool),
    I32(i32),
    U32(u32),
    F32(f32),
    AInt(i64),
    AFloat(f64),
    /// A vector, array or struct of constants.
    Composite(Vec<Const>),
}

#[derive(Clone, Debug)]
pub struct StructMember {
    /// Set by `@location` or `@builtin` on the member.
    pub io: Option<Io>,
    pub name: String,
    pub ty: Type,
    pub offset: u32,
}

#[derive(Clone, Debug)]
pub struct StructDef {
    pub name: String,
    pub members: Vec<StructMember>,
    pub size: u32,
    pub align: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Space {
    Private,
    Workgroup,
    Uniform,
    StorageRead,
    StorageReadWrite,
}

#[derive(Clone, Debug)]
pub struct Global {
    pub name: String,
    pub ty: Type,
    pub space: Space,
    pub binding: Option<(u32, u32)>,
    pub init: Option<Const>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

pub use super::ast::BinOp;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Builtin {
    /// component-wise float math
    Abs,
    Acos,
    Asin,
    Atan,
    Atan2,
    Ceil,
    Cos,
    Cosh,
    Exp,
    Exp2,
    Floor,
    Fract,
    InverseSqrt,
    Log,
    Log2,
    Round,
    Sign,
    Sin,
    Sinh,
    Sqrt,
    Tan,
    Tanh,
    Trunc,
    Saturate,
    Pow,
    Step,
    Max,
    Min,
    Clamp,
    Mix,
    Fma,
    Smoothstep,
    /// vectors
    Dot,
    Length,
    Distance,
    Normalize,
    Cross,
    /// bits
    CountOneBits,
    CountLeadingZeros,
    CountTrailingZeros,
    ReverseBits,
    FirstLeadingBit,
    FirstTrailingBit,
    ExtractBits,
    InsertBits,
    /// selection and reduction
    Select,
    All,
    Any,
    /// packing
    Pack2x16Float,
    Unpack2x16Float,
    /// memory
    ArrayLength,
    WorkgroupBarrier,
    StorageBarrier,
    AtomicLoad,
    AtomicStore,
    AtomicAdd,
    AtomicSub,
    AtomicMax,
    AtomicMin,
    AtomicAnd,
    AtomicOr,
    AtomicXor,
    AtomicExchange,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub ty: Type,
    pub kind: ExprKind,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Const(Const),
    Local(usize),
    Param(usize),
    Global(usize),
    Unary(UnOp, Box<Expr>),
    /// Operands are of one type, except that one side of an arithmetic operator may be a scalar against a vector,
    /// and the right side of a shift is u32.
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call(usize, Vec<Expr>),
    Builtin(Builtin, Vec<Expr>),
    /// A vector from scalars and vectors (or one scalar, splat), an array or a struct from its elements.
    Construct(Vec<Expr>),
    /// Element-wise value conversion to `ty` (f32(x), u32(v), vec3<f32>(vec3<u32>)).
    Convert(Box<Expr>),
    Bitcast(Box<Expr>),
    Member(Box<Expr>, u32),
    Swizzle(Box<Expr>, Vec<u8>),
    Index(Box<Expr>, Box<Expr>),
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Init(usize, Expr),
    Assign(Expr, Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    /// Body, continuing block, and an optional `break if`.
    Loop(Vec<Stmt>, Vec<Stmt>, Option<Expr>),
    /// Value, then cases: selectors (None is default) and body; bodies do not fall through.
    Switch(Expr, Vec<(Vec<Option<i64>>, Vec<Stmt>)>),
    Break,
    Continue,
    Return(Option<Expr>),
    Discard,
    Expr(Expr),
    Block(Vec<Stmt>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BuiltinInput {
    LocalInvocationId,
    GlobalInvocationId,
    WorkgroupId,
    LocalInvocationIndex,
    NumWorkgroups,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Compute,
    Vertex,
    Fragment,
}

/// Where a graphics stage value comes from or goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Io {
    Location(u32),
    Position,
    VertexIndex,
    InstanceIndex,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub stage: Stage,
    /// Per parameter of a graphics entry point: one value, or one per member of a struct parameter.
    pub args: Vec<Vec<Io>>,
    /// Where a graphics entry point's result goes: one value, or one per member of a struct.
    pub outputs: Vec<Io>,
    pub workgroup_size: [u32; 3],
    /// (parameter index, which builtin it receives)
    pub inputs: Vec<(usize, BuiltinInput)>,
}

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub ty: Type,
}

#[derive(Clone, Debug)]
pub struct Function {
    pub name: String,
    pub params: Vec<Type>,
    pub ret: Option<Type>,
    pub locals: Vec<Local>,
    pub body: Vec<Stmt>,
    pub entry: Option<Entry>,
}

#[derive(Clone, Debug, Default)]
pub struct Module {
    pub structs: Vec<StructDef>,
    pub globals: Vec<Global>,
    pub functions: Vec<Function>,
}

impl Module {
    pub fn entry_point(&self, name: &str) -> Option<usize> {
        self.functions.iter().position(|f| f.entry.is_some() && f.name == name)
    }

    pub fn align_of(&self, t: &Type) -> u32 {
        match t {
            Type::Scalar(_) | Type::Atomic(_) | Type::AbstractInt | Type::AbstractFloat => 4,
            Type::Vector(2, _) => 8,
            Type::Vector(_, _) => 16,
            Type::Array(e, _) => self.align_of(e),
            Type::Struct(i) => self.structs[*i].align,
        }
    }

    pub fn size_of(&self, t: &Type) -> u32 {
        match t {
            Type::Scalar(_) | Type::Atomic(_) | Type::AbstractInt | Type::AbstractFloat => 4,
            Type::Vector(n, _) => 4 * *n as u32,
            Type::Array(e, n) => self.stride_of(e) * n.unwrap_or(0),
            Type::Struct(i) => self.structs[*i].size,
        }
    }

    pub fn stride_of(&self, e: &Type) -> u32 {
        let a = self.align_of(e);
        self.size_of(e).div_ceil(a) * a
    }
}
