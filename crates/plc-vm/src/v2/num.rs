//! Calculating with REAL and LREAL, and making integers of them.
//!
//! The functions are those of `libm`, without its feature `arch`, so every PC gives the same
//! bits.

use super::op::{Cmp, IntType, Math1, Math2, Math3};

/// R-5.3.4 and R-5.3.5: halves go to the even number, and what is outside `w` becomes its
/// nearest limit. NaN gives 0. The result of U64 is its bit pattern.
pub fn f64_to_int(v: f64, w: IntType) -> i64 {
    // `rint` rounds halves to even. `as` stops at the limits of the type and makes 0 of NaN.
    let v = libm::rint(v);
    match w {
        IntType::I8 => i64::from(v as i8),
        IntType::U8 => i64::from(v as u8),
        IntType::I16 => i64::from(v as i16),
        IntType::U16 => i64::from(v as u16),
        IntType::I32 => i64::from(v as i32),
        IntType::U32 => i64::from(v as u32),
        IntType::I64 => v as i64,
        IntType::U64 => v as u64 as i64,
    }
}

/// As [`f64_to_int`]. Every REAL is exactly an LREAL.
pub fn f32_to_int(v: f32, w: IntType) -> i64 {
    f64_to_int(f64::from(v), w)
}

/// `TRUNC`: drops the fraction and gives a DINT.
pub fn trunc64(v: f64) -> i64 {
    i64::from(v as i32)
}

/// As [`trunc64`].
pub fn trunc32(v: f32) -> i64 {
    i64::from(v as i32)
}

/// Infinity and NaN are no whole numbers.
fn is_whole(v: f64) -> bool {
    v.is_finite() && libm::trunc(v) == v
}

/// The functions for one type of real.
macro_rules! reals {
    (
        $ty:ty, $math1:ident, $math2:ident, $math3:ident, $cmp:ident, $min:ident, $max:ident,
        $fabs:ident, $sqrt:ident, $ln:ident, $log:ident, $exp:ident, $sin:ident, $cos:ident,
        $tan:ident, $asin:ident, $acos:ident, $atan:ident, $pow:ident, $atan2:ident
    ) => {
        /// The smaller one. With a NaN the other one, of two equal ones the first (R-9.5.1).
        fn $min(a: $ty, b: $ty) -> $ty {
            if a.is_nan() || b < a {
                b
            } else {
                a
            }
        }

        fn $max(a: $ty, b: $ty) -> $ty {
            if a.is_nan() || b > a {
                b
            } else {
                a
            }
        }

        pub fn $math1(math: Math1, a: $ty) -> $ty {
            match math {
                Math1::Neg => -a,
                Math1::Abs => libm::$fabs(a),
                Math1::Sqrt => libm::$sqrt(a),
                Math1::Ln => libm::$ln(a),
                Math1::Log => libm::$log(a),
                Math1::Exp => libm::$exp(a),
                Math1::Sin => libm::$sin(a),
                Math1::Cos => libm::$cos(a),
                Math1::Tan => libm::$tan(a),
                Math1::Asin => libm::$asin(a),
                Math1::Acos => libm::$acos(a),
                Math1::Atan => libm::$atan(a),
            }
        }

        /// `Pow` takes base and exponent, `Atan2` Y and X.
        pub fn $math2(math: Math2, a: $ty, b: $ty) -> $ty {
            match math {
                Math2::Add => a + b,
                Math2::Sub => a - b,
                Math2::Mul => a * b,
                Math2::Div => a / b,
                Math2::Min => $min(a, b),
                Math2::Max => $max(a, b),
                // `libm` gives a number for -INF ** 0.5 and the like (R-9.6.3).
                Math2::Pow if a < 0.0 && b != 0.0 && !is_whole(f64::from(b)) => <$ty>::NAN,
                Math2::Pow => libm::$pow(a, b),
                Math2::Atan2 => libm::$atan2(a, b),
            }
        }

        /// `LIMIT(MN, IN, MX)`, `NORM_X(MIN, VALUE, MAX)` and `SCALE_X(MIN, VALUE, MAX)`.
        pub fn $math3(math: Math3, a: $ty, b: $ty, c: $ty) -> $ty {
            match math {
                Math3::Limit => $min($max(b, a), c),
                Math3::Norm if c == a => 0.0,
                Math3::Norm => (b - a) / (c - a),
                Math3::Scale => b * (c - a) + a,
            }
        }

        /// With a NaN only `Ne` is true.
        pub fn $cmp(cmp: Cmp, a: $ty, b: $ty) -> bool {
            match cmp {
                Cmp::Eq => a == b,
                Cmp::Ne => a != b,
                Cmp::Lt => a < b,
                Cmp::Le => a <= b,
                Cmp::Gt => a > b,
                Cmp::Ge => a >= b,
            }
        }
    };
}

reals!(
    f32, math1_32, math2_32, math3_32, cmp32, min32, max32, fabsf, sqrtf, logf, log10f, expf, sinf,
    cosf, tanf, asinf, acosf, atanf, powf, atan2f
);
reals!(
    f64, math1_64, math2_64, math3_64, cmp64, min64, max64, fabs, sqrt, log, log10, exp, sin, cos,
    tan, asin, acos, atan, pow, atan2
);
