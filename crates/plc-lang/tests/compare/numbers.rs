//! Numbers as `docs/language.md` describes them.

use std::cmp::Ordering;

use plc_lang::v2::literal::range;
use plc_lang::v2::tree::Operation;
use plc_vm::v2::Elementary;

/// The value modulo 2 to the power of the bits (R-5.3.1).
pub fn wrap(value: i128, ty: Elementary) -> i128 {
    let (low, high) = range(ty).expect("an integer type");
    let size = high - low + 1;
    (value.rem_euclid(size) - low).rem_euclid(size) + low
}

/// R-5.3.4 and R-5.3.5.
pub fn nearest(value: f64, ty: Elementary) -> i128 {
    let (low, high) = range(ty).expect("an integer type");
    if value.is_nan() {
        return 0;
    }
    let floor = value.floor();
    let rest = value - floor;
    let up = rest > 0.5 || (rest == 0.5 && floor % 2.0 != 0.0);
    // Far outside every type, this stops at the limits of 128 bits.
    let whole = if up { floor + 1.0 } else { floor } as i128;
    whole.clamp(low, high)
}

/// R-6.6.1 to R-6.6.5. `None` is a comparison with NaN.
pub fn compares(op: Operation, order: Option<Ordering>) -> bool {
    match op {
        Operation::Equal => order == Some(Ordering::Equal),
        Operation::NotEqual => order != Some(Ordering::Equal),
        Operation::Less => order == Some(Ordering::Less),
        Operation::Greater => order == Some(Ordering::Greater),
        Operation::LessEqual => matches!(order, Some(Ordering::Less | Ordering::Equal)),
        Operation::GreaterEqual => matches!(order, Some(Ordering::Greater | Ordering::Equal)),
        other => panic!("{other:?} is no comparison"),
    }
}

/// R-9.6.3.
pub fn power(base: f64, exponent: f64) -> f64 {
    let whole = exponent.is_finite() && exponent.fract() == 0.0;
    if exponent == 0.0 {
        1.0
    } else if base < 0.0 && !whole {
        f64::NAN
    } else {
        libm::pow(base, exponent)
    }
}

pub fn power32(base: f32, exponent: f32) -> f32 {
    let whole = exponent.is_finite() && exponent.fract() == 0.0;
    if exponent == 0.0 {
        1.0
    } else if base < 0.0 && !whole {
        f32::NAN
    } else {
        libm::powf(base, exponent)
    }
}
