//! Constant folding for the checker: scalar operators, conversions and the zero value of a type. Abstract numbers
//! (`1`, `1.5` without a suffix) are folded in i64 and f64 and only become i32, u32 or f32 where a type asks for it.

use super::ir::*;

pub fn zero(m: &Module, t: &Type) -> Const {
    match t {
        Type::Scalar(Scalar::Bool) => Const::Bool(false),
        Type::Scalar(Scalar::I32) => Const::I32(0),
        Type::Scalar(Scalar::U32) | Type::Atomic(Scalar::U32) => Const::U32(0),
        Type::Atomic(Scalar::I32) => Const::I32(0),
        Type::Scalar(Scalar::F32) | Type::Atomic(Scalar::F32) => Const::F32(0.0),
        Type::Atomic(Scalar::Bool) => Const::Bool(false),
        Type::AbstractInt => Const::AInt(0),
        Type::AbstractFloat => Const::AFloat(0.0),
        Type::Vector(n, s) => Const::Composite(vec![zero(m, &Type::Scalar(*s)); *n as usize]),
        Type::Array(e, n) => Const::Composite(vec![zero(m, e); n.unwrap_or(0) as usize]),
        Type::Struct(i) => Const::Composite(m.structs[*i].members.iter().map(|f| zero(m, &f.ty)).collect()),
    }
}

/// The value as f64 when it is a number.
fn num(c: &Const) -> Option<f64> {
    Some(match c {
        Const::I32(v) => *v as f64,
        Const::U32(v) => *v as f64,
        Const::F32(v) => *v as f64,
        Const::AInt(v) => *v as f64,
        Const::AFloat(v) => *v,
        _ => return None,
    })
}

/// A scalar constant converted to another scalar type (a value conversion, as f32(x) does).
pub fn convert(c: &Const, to: Scalar) -> Option<Const> {
    let v = match c {
        Const::Bool(b) => {
            let n = *b as u8;
            return Some(match to {
                Scalar::Bool => Const::Bool(*b),
                Scalar::I32 => Const::I32(n as i32),
                Scalar::U32 => Const::U32(n as u32),
                Scalar::F32 => Const::F32(n as f32),
            });
        }
        Const::AInt(v) => {
            return Some(match to {
                Scalar::Bool => Const::Bool(*v != 0),
                Scalar::I32 => Const::I32(i32::try_from(*v).ok()?),
                Scalar::U32 => Const::U32(u32::try_from(*v).ok()?),
                Scalar::F32 => Const::F32(*v as f32),
            });
        }
        Const::Composite(_) => return None,
        other => num(other)?,
    };
    Some(match to {
        Scalar::Bool => Const::Bool(v != 0.0),
        // Float to integer saturates, NaN is zero (what WGSL says for a runtime conversion).
        Scalar::I32 => Const::I32(if v.is_nan() { 0 } else { v.clamp(i32::MIN as f64, i32::MAX as f64) as i32 }),
        Scalar::U32 => Const::U32(if v.is_nan() { 0 } else { v.clamp(0.0, u32::MAX as f64) as u32 }),
        Scalar::F32 => Const::F32(v as f32),
    })
}

pub fn unary(op: UnOp, c: &Const) -> Option<Const> {
    Some(match (op, c) {
        (UnOp::Neg, Const::I32(v)) => Const::I32(v.wrapping_neg()),
        (UnOp::Neg, Const::F32(v)) => Const::F32(-v),
        (UnOp::Neg, Const::AInt(v)) => Const::AInt(v.checked_neg()?),
        (UnOp::Neg, Const::AFloat(v)) => Const::AFloat(-v),
        (UnOp::Not, Const::Bool(v)) => Const::Bool(!v),
        (UnOp::BitNot, Const::I32(v)) => Const::I32(!v),
        (UnOp::BitNot, Const::U32(v)) => Const::U32(!v),
        (UnOp::BitNot, Const::AInt(v)) => Const::AInt(!v),
        _ => return None,
    })
}

/// A binary operator over two scalar constants of the same type (a shift's right side is a u32 or abstract int).
pub fn binary(op: BinOp, a: &Const, b: &Const) -> Option<Const> {
    use BinOp::*;
    match (a, b) {
        (Const::Bool(x), Const::Bool(y)) => Some(Const::Bool(match op {
            And | LAnd => *x && *y,
            Or | LOr => *x || *y,
            Xor | Ne => x != y,
            Eq => x == y,
            _ => return None,
        })),
        (Const::I32(x), _) => {
            let (x, y) = (*x, int_rhs(b)?);
            Some(match op {
                Add => Const::I32(x.wrapping_add(y as i32)),
                Sub => Const::I32(x.wrapping_sub(y as i32)),
                Mul => Const::I32(x.wrapping_mul(y as i32)),
                Div => Const::I32(if y == 0 { return None } else { x.wrapping_div(y as i32) }),
                Rem => Const::I32(if y == 0 { return None } else { x.wrapping_rem(y as i32) }),
                And => Const::I32(x & y as i32),
                Or => Const::I32(x | y as i32),
                Xor => Const::I32(x ^ y as i32),
                Shl => Const::I32(x.wrapping_shl(y as u32 & 31)),
                Shr => Const::I32(x.wrapping_shr(y as u32 & 31)),
                Eq => Const::Bool(x == y as i32),
                Ne => Const::Bool(x != y as i32),
                Lt => Const::Bool(x < y as i32),
                Le => Const::Bool(x <= y as i32),
                Gt => Const::Bool(x > y as i32),
                Ge => Const::Bool(x >= y as i32),
                _ => return None,
            })
        }
        (Const::U32(x), _) => {
            let (x, y) = (*x, int_rhs(b)? as u32);
            Some(match op {
                Add => Const::U32(x.wrapping_add(y)),
                Sub => Const::U32(x.wrapping_sub(y)),
                Mul => Const::U32(x.wrapping_mul(y)),
                Div => Const::U32(x.checked_div(y)?),
                Rem => Const::U32(x.checked_rem(y)?),
                And => Const::U32(x & y),
                Or => Const::U32(x | y),
                Xor => Const::U32(x ^ y),
                Shl => Const::U32(x.wrapping_shl(y & 31)),
                Shr => Const::U32(x.wrapping_shr(y & 31)),
                Eq => Const::Bool(x == y),
                Ne => Const::Bool(x != y),
                Lt => Const::Bool(x < y),
                Le => Const::Bool(x <= y),
                Gt => Const::Bool(x > y),
                Ge => Const::Bool(x >= y),
                _ => return None,
            })
        }
        (Const::F32(x), Const::F32(y)) => {
            let (x, y) = (*x, *y);
            Some(match op {
                Add => Const::F32(x + y),
                Sub => Const::F32(x - y),
                Mul => Const::F32(x * y),
                Div => Const::F32(x / y),
                Rem => Const::F32(x % y),
                Eq => Const::Bool(x == y),
                Ne => Const::Bool(x != y),
                Lt => Const::Bool(x < y),
                Le => Const::Bool(x <= y),
                Gt => Const::Bool(x > y),
                Ge => Const::Bool(x >= y),
                _ => return None,
            })
        }
        (Const::AInt(x), Const::AInt(y)) => {
            let (x, y) = (*x, *y);
            Some(match op {
                Add => Const::AInt(x.checked_add(y)?),
                Sub => Const::AInt(x.checked_sub(y)?),
                Mul => Const::AInt(x.checked_mul(y)?),
                Div => Const::AInt(x.checked_div(y)?),
                Rem => Const::AInt(x.checked_rem(y)?),
                And => Const::AInt(x & y),
                Or => Const::AInt(x | y),
                Xor => Const::AInt(x ^ y),
                Shl => Const::AInt(x.checked_shl(u32::try_from(y).ok()?)?),
                Shr => Const::AInt(x.checked_shr(u32::try_from(y).ok()?)?),
                Eq => Const::Bool(x == y),
                Ne => Const::Bool(x != y),
                Lt => Const::Bool(x < y),
                Le => Const::Bool(x <= y),
                Gt => Const::Bool(x > y),
                Ge => Const::Bool(x >= y),
                _ => return None,
            })
        }
        (Const::AFloat(x), Const::AFloat(y)) => {
            let (x, y) = (*x, *y);
            Some(match op {
                Add => Const::AFloat(x + y),
                Sub => Const::AFloat(x - y),
                Mul => Const::AFloat(x * y),
                Div => Const::AFloat(x / y),
                Rem => Const::AFloat(x % y),
                Eq => Const::Bool(x == y),
                Ne => Const::Bool(x != y),
                Lt => Const::Bool(x < y),
                Le => Const::Bool(x <= y),
                Gt => Const::Bool(x > y),
                Ge => Const::Bool(x >= y),
                _ => return None,
            })
        }
        _ => None,
    }
}

fn int_rhs(c: &Const) -> Option<i64> {
    match c {
        Const::I32(v) => Some(*v as i64),
        Const::U32(v) => Some(*v as i64),
        Const::AInt(v) => Some(*v),
        _ => None,
    }
}
