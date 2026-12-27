//! Integer arithmetic (chapters 5, 6, 7.5 and 9.7 of `docs/language.md`).
//!
//! A value is an `i64` that holds the number, and for ULINT and LWORD its 64 bits. Every function
//! gives a result for every `i64`, also for one that is outside its type.

use core::cmp::Ordering;

use super::{Cmp, IntType};

/// The low bits of `v`, extended to 64 bits from the type (R-5.3.1).
#[inline(always)]
pub fn wrap(v: i64, ty: IntType) -> i64 {
    match ty {
        IntType::I8 => i64::from(v as i8),
        IntType::U8 => i64::from(v as u8),
        IntType::I16 => i64::from(v as i16),
        IntType::U16 => i64::from(v as u16),
        IntType::I32 => i64::from(v as i32),
        IntType::U32 => i64::from(v as u32),
        IntType::I64 | IntType::U64 => v,
    }
}

/// `None` when `b` is 0.
#[inline(always)]
pub fn div(a: i64, b: i64, ty: IntType) -> Option<i64> {
    let quotient = match ty {
        _ if b == 0 => return None,
        IntType::U64 => (a as u64 / b as u64) as i64,
        _ => a.wrapping_div(b),
    };
    Some(wrap(quotient, ty))
}

/// `None` when `b` is 0.
#[inline(always)]
pub fn rem(a: i64, b: i64, ty: IntType) -> Option<i64> {
    let rest = match ty {
        _ if b == 0 => return None,
        IntType::U64 => (a as u64 % b as u64) as i64,
        _ => a.wrapping_rem(b),
    };
    Some(wrap(rest, ty))
}

/// The lowest value stays itself. An unsigned value doesn't change.
#[inline(always)]
pub fn abs(v: i64, ty: IntType) -> i64 {
    if ty.is_signed() {
        wrap(v.wrapping_abs(), ty)
    } else {
        v
    }
}

/// Compares ULINT and LWORD without a sign.
#[inline(always)]
pub fn order(a: i64, b: i64, unsigned: bool) -> Ordering {
    if unsigned {
        (a as u64).cmp(&(b as u64))
    } else {
        a.cmp(&b)
    }
}

#[inline(always)]
pub fn compare(cmp: Cmp, a: i64, b: i64, unsigned: bool) -> bool {
    let order = order(a, b, unsigned);
    match cmp {
        Cmp::Eq => order.is_eq(),
        Cmp::Ne => order.is_ne(),
        Cmp::Lt => order.is_lt(),
        Cmp::Le => order.is_le(),
        Cmp::Gt => order.is_gt(),
        Cmp::Ge => order.is_ge(),
    }
}

/// The first of two equal values, which are the same number anyway.
#[inline(always)]
pub fn min(a: i64, b: i64, unsigned: bool) -> i64 {
    if order(b, a, unsigned).is_lt() {
        b
    } else {
        a
    }
}

#[inline(always)]
pub fn max(a: i64, b: i64, unsigned: bool) -> i64 {
    if order(b, a, unsigned).is_gt() {
        b
    } else {
        a
    }
}

/// The bits of `v` in its type, without a sign.
fn bits(v: i64, ty: IntType) -> u64 {
    v as u64 & (u64::MAX >> (64 - ty.bits()))
}

/// Shifts to the left. All bits are gone from `n` equal to the number of bits.
pub fn shl(v: i64, n: i64, ty: IntType) -> i64 {
    match n {
        ..=0 => v,
        _ if n >= i64::from(ty.bits()) => 0,
        _ => wrap(v << n, ty),
    }
}

/// Shifts to the right, with zeros from the left.
pub fn shr(v: i64, n: i64, ty: IntType) -> i64 {
    match n {
        ..=0 => v,
        _ if n >= i64::from(ty.bits()) => 0,
        _ => wrap((bits(v, ty) >> n) as i64, ty),
    }
}

/// Rotates to the left.
pub fn rol(v: i64, n: i64, ty: IntType) -> i64 {
    let n = n.max(0) % i64::from(ty.bits());
    rotate(v, n, ty)
}

/// Rotates to the right.
pub fn ror(v: i64, n: i64, ty: IntType) -> i64 {
    let n = n.max(0) % i64::from(ty.bits());
    rotate(v, i64::from(ty.bits()) - n, ty)
}

/// To the left by `n`, from 0 to the number of bits.
fn rotate(v: i64, n: i64, ty: IntType) -> i64 {
    let size = i64::from(ty.bits());
    if n == 0 || n == size {
        return v;
    }
    let bits = bits(v, ty);
    wrap((bits << n | bits >> (size - n)) as i64, ty)
}

/// Whether a FOR does a pass with `i` (R-7.5.4). `None` when the step is 0.
pub fn loop_test(i: i64, limit: i64, step: i64, ty: IntType) -> Option<bool> {
    let order = order(i, limit, ty == IntType::U64);
    match step.signum() {
        1 => Some(order.is_le()),
        -1 => Some(order.is_ge()),
        _ => None,
    }
}

/// Adds the step (R-7.5.5). Gives whether there is another pass, and the new value. When that
/// doesn't fit the type, the old value stays and the loop is ready.
pub fn loop_next(i: i64, limit: i64, step: i64, ty: IntType) -> (bool, i64) {
    let next = match ty {
        IntType::U64 => (i as u64).checked_add_signed(step).map(|v| v as i64),
        _ => i.checked_add(step).filter(|v| wrap(*v, ty) == *v),
    };
    match next {
        Some(next) => (loop_test(next, limit, step, ty) == Some(true), next),
        None => (false, i),
    }
}
