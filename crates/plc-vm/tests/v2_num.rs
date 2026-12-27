//! Calculating with reals, against the tables and examples of the language.

mod v2_rng;

use plc_vm::v2::num::*;
use plc_vm::v2::{Cmp, IntType, Math1, Math2, Math3};
use v2_rng::Rng;

const NAN: f64 = f64::NAN;
const INF: f64 = f64::INFINITY;

/// Equal bits, or both NaN.
#[track_caller]
fn same(a: f64, b: f64) {
    assert!(
        a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan(),
        "{a} is not {b}"
    );
}

#[track_caller]
fn same32(a: f32, b: f32) {
    assert!(
        a.to_bits() == b.to_bits() || a.is_nan() && b.is_nan(),
        "{a} is not {b}"
    );
}

#[test]
fn r_5_3_4_and_r_5_3_5_real_to_integer() {
    use IntType::*;
    for (v, w, expected) in [
        (2.5, I16, 2),
        (3.5, I16, 4),
        (-2.5, I16, -2),
        (-3.5, I16, -4),
        (0.5, I32, 0),
        (1.5, I32, 2),
        (0.499_999_999_999_999_94, I64, 0),
        (-0.499_999_999_999_999_94, I64, 0),
        (4_503_599_627_370_497.0, I64, 4_503_599_627_370_497),
        (1.0e10, I16, 32767),
        (-3.0, U8, 0),
        (INF, I16, 32767),
        (-INF, I16, -32768),
        (INF, U16, 65535),
        (-INF, U64, 0),
        (NAN, I8, 0),
        (NAN, I64, 0),
        (NAN, U64, 0),
    ] {
        assert_eq!(f64_to_int(v, w), expected, "{v} to {w:?}");
        assert_eq!(f32_to_int(v as f32, w), f64_to_int(f64::from(v as f32), w));
    }
}

/// Lowest and highest value of each type, as the result has them.
const LIMITS: [(IntType, i128, i128); 8] = [
    (IntType::I8, -128, 127),
    (IntType::U8, 0, 255),
    (IntType::I16, -32768, 32767),
    (IntType::U16, 0, 65535),
    (IntType::I32, -2_147_483_648, 2_147_483_647),
    (IntType::U32, 0, 4_294_967_295),
    (IntType::I64, i64::MIN as i128, i64::MAX as i128),
    (IntType::U64, 0, u64::MAX as i128),
];

#[test]
fn every_limit_of_every_integer_type() {
    for (w, low, high) in LIMITS {
        let result = |n: i128| n as i64;
        // Just below, at and above the limits and the halves next to them. Where a real
        // can't hold the number, the nearest reals on both sides are used.
        for limit in [low, high] {
            let at = limit as f64;
            for v in [
                at.next_down(),
                at,
                at.next_up(),
                at - 1.0,
                at - 0.6,
                at - 0.5,
                at - 0.4,
                at + 0.4,
                at + 0.5,
                at + 0.6,
                at + 1.0,
            ] {
                let expected = (v.round_ties_even() as i128).clamp(low, high);
                assert_eq!(f64_to_int(v, w), result(expected), "{v} to {w:?}");
            }
            let at = limit as f32;
            for v in [at.next_down(), at, at.next_up(), at - 0.5, at + 0.5] {
                let expected = (v.round_ties_even() as i128).clamp(low, high);
                assert_eq!(f32_to_int(v, w), result(expected), "{v} to {w:?}");
            }
        }
    }
    // Spelled out, so that the calculation above can't share a mistake with the code.
    use IntType::*;
    for (v, w, expected) in [
        (127.5, I8, 127),
        (126.5, I8, 126),
        (-128.5, I8, -128),
        (-129.0, I8, -128),
        (255.5, U8, 255),
        (-0.5, U8, 0),
        (-0.6, U8, 0),
        (32766.5, I16, 32766),
        (32767.5, I16, 32767),
        (65534.5, U16, 65534),
        (2_147_483_646.5, I32, 2_147_483_646),
        (-2_147_483_649.0, I32, -2_147_483_648),
        (4_294_967_296.0, U32, 4_294_967_295),
        (9_223_372_036_854_774_784.0, I64, 9_223_372_036_854_774_784),
        (9_223_372_036_854_775_808.0, I64, i64::MAX),
        (-9_223_372_036_854_775_808.0, I64, i64::MIN),
        (9_223_372_036_854_775_808.0, U64, i64::MIN),
        (18_446_744_073_709_549_568.0, U64, -2048),
        (18_446_744_073_709_551_616.0, U64, -1),
    ] {
        assert_eq!(f64_to_int(v, w), expected, "{v} to {w:?}");
    }
}

#[test]
fn r_9_6_5_trunc_drops_the_fraction_and_gives_a_dint() {
    for (v, expected) in [
        (2.7, 2),
        (-2.7, -2),
        (-0.9, 0),
        (2_147_483_647.9, 2_147_483_647),
        (2_147_483_648.0, 2_147_483_647),
        (-2_147_483_648.9, -2_147_483_648),
        (-2_147_483_649.0, -2_147_483_648),
        (INF, 2_147_483_647),
        (-INF, -2_147_483_648),
        (NAN, 0),
    ] {
        assert_eq!(trunc64(v), expected, "{v}");
    }
    assert_eq!(trunc32(2.7), 2);
    assert_eq!(trunc32(-2.7), -2);
    assert_eq!(trunc32(2_147_483_520.0), 2_147_483_520);
    assert_eq!(trunc32(2_147_483_648.0), 2_147_483_647);
    assert_eq!(trunc32(f32::NAN), 0);
}

#[test]
fn time_with_reals_r_5_3_9_r_5_3_10_and_r_6_5_3() {
    let time = |ms: f64| f64_to_int(math2_64(Math2::Mul, ms, 1_000_000.0), IntType::I64);
    assert_eq!(time(0.5), 500_000); // REAL_TO_TIME(0.5) is T#500us
    let second = 1_000_000_000.0;
    let product = math2_64(Math2::Mul, second, 0.5);
    assert_eq!(f64_to_int(product, IntType::I64), 500_000_000);
    let by_zero = math2_64(Math2::Div, second, 0.0);
    assert_eq!(f64_to_int(by_zero, IntType::I64), i64::MAX);
    assert_eq!(math2_64(Math2::Div, 1_500_000.0, 1_000_000.0), 1.5);
}

#[test]
fn r_6_4_7_and_r_6_4_8_reals_follow_ieee_754() {
    same32(math2_32(Math2::Div, 1.0, 0.0), f32::INFINITY);
    same32(math2_32(Math2::Div, 0.0, 0.0), f32::NAN);
    same(math2_64(Math2::Div, -1.0, 0.0), -INF);
    // Each operation rounds to its own type, halves to even.
    same32(math2_32(Math2::Add, 16_777_216.0, 1.0), 16_777_216.0);
    same(math2_64(Math2::Add, 16_777_216.0, 1.0), 16_777_217.0);
    same32(math2_32(Math2::Sub, 1.0, 3.0), -2.0);
    same32(math2_32(Math2::Mul, f32::MAX, 2.0), f32::INFINITY);
    same(math1_64(Math1::Neg, 0.0), -0.0);
    same32(math1_32(Math1::Neg, -2.5), 2.5);
    same(math1_64(Math1::Abs, -0.0), 0.0);
    same32(math1_32(Math1::Abs, f32::NEG_INFINITY), f32::INFINITY);
}

#[test]
fn r_6_6_1_and_r_6_6_2_comparing_reals() {
    use Cmp::*;
    // Then Eq, Ne, Lt, Le, Gt, Ge.
    for (a, b, expected) in [
        (1.0, 2.0, [false, true, true, true, false, false]),
        (2.0, 2.0, [true, false, false, true, false, true]),
        (3.0, 2.0, [false, true, false, false, true, true]),
        (-0.0, 0.0, [true, false, false, true, false, true]),
        (NAN, 1.0, [false, true, false, false, false, false]),
        (1.0, NAN, [false, true, false, false, false, false]),
        (NAN, NAN, [false, true, false, false, false, false]),
    ] {
        for (cmp, expected) in [Eq, Ne, Lt, Le, Gt, Ge].into_iter().zip(expected) {
            assert_eq!(cmp64(cmp, a, b), expected, "{a} {cmp:?} {b}");
            assert_eq!(cmp32(cmp, a as f32, b as f32), expected, "{a} {cmp:?} {b}");
        }
    }
}

#[test]
fn r_9_5_1_min_and_max() {
    for (a, b, min, max) in [
        (1.0, 2.0, 1.0, 2.0),
        (2.0, 1.0, 1.0, 2.0),
        (NAN, 2.0, 2.0, 2.0),
        (2.0, NAN, 2.0, 2.0),
        (NAN, NAN, NAN, NAN),
        (-0.0, 0.0, -0.0, -0.0),
        (0.0, -0.0, 0.0, 0.0),
        (-INF, INF, -INF, INF),
    ] {
        same(math2_64(Math2::Min, a, b), min);
        same(math2_64(Math2::Max, a, b), max);
        same32(math2_32(Math2::Min, a as f32, b as f32), min as f32);
        same32(math2_32(Math2::Max, a as f32, b as f32), max as f32);
    }
}

#[test]
fn r_9_5_2_limit_is_min_of_max() {
    for (mn, v, mx, expected) in [
        (0.0, 5.0, 9.0, 5.0),
        (0.0, -5.0, 9.0, 0.0),
        (0.0, 15.0, 9.0, 9.0),
        (9.0, 5.0, 0.0, 0.0),
        (1.0, NAN, 9.0, 1.0),
        (NAN, 5.0, 9.0, 5.0),
        (1.0, 5.0, NAN, 5.0),
        (NAN, NAN, NAN, NAN),
        // Of two equal values the first: MAX(IN, MN), then MIN(.., MX).
        (0.0, -0.0, 1.0, -0.0),
        (-1.0, 0.0, -0.0, 0.0),
    ] {
        same(math3_64(Math3::Limit, mn, v, mx), expected);
        let (mn, v, mx) = (mn as f32, v as f32, mx as f32);
        same32(math3_32(Math3::Limit, mn, v, mx), expected as f32);
    }
}

#[test]
fn r_9_9_norm_x_and_scale_x() {
    for (min, v, max, norm, scale) in [
        (0.0, 200.0, 100.0, 2.0, 20_000.0),
        (10.0, 15.0, 20.0, 0.5, 160.0),
        (5.0, 7.0, 5.0, 0.0, 5.0),
        (0.0, 7.0, -0.0, 0.0, 0.0),
        (INF, 7.0, INF, 0.0, NAN),
        (NAN, 7.0, NAN, NAN, NAN),
        (20.0, 0.25, 10.0, 1.975, 17.5),
    ] {
        same(math3_64(Math3::Norm, min, v, max), norm);
        same(math3_64(Math3::Scale, min, v, max), scale);
        let (min, v, max) = (min as f32, v as f32, max as f32);
        same32(math3_32(Math3::Norm, min, v, max), norm as f32);
        same32(math3_32(Math3::Scale, min, v, max), scale as f32);
    }
    // The example with a raw analog value.
    let norm = math3_32(Math3::Norm, 0.0, 13824.0, 27648.0);
    same32(math3_32(Math3::Scale, 0.0, norm, 80.0), 40.0);
}

/// Every function of one argument, with its inputs and results.
#[test]
fn r_9_6_1_the_functions_of_one_argument() {
    use Math1::*;
    let pi = std::f64::consts::PI;
    for (math, v, expected) in [
        (Sqrt, 4.0, 2.0),
        (Sqrt, -1.0, NAN),
        (Sqrt, -0.0, -0.0),
        (Ln, 1.0, 0.0),
        (Ln, 0.0, -INF),
        (Ln, -1.0, NAN),
        (Log, 1000.0, 3.0),
        (Log, 0.0, -INF),
        (Log, -1.0, NAN),
        (Exp, 0.0, 1.0),
        (Exp, -INF, 0.0),
        (Exp, 1000.0, INF),
        (Sin, 0.0, 0.0),
        (Sin, INF, NAN),
        (Cos, 0.0, 1.0),
        (Cos, INF, NAN),
        (Tan, 0.0, 0.0),
        (Tan, INF, NAN),
        (Asin, 0.0, 0.0),
        (Asin, 1.0, pi / 2.0),
        (Asin, 1.5, NAN),
        (Acos, 1.0, 0.0),
        (Acos, -1.0, pi),
        (Acos, -1.5, NAN),
        (Atan, INF, pi / 2.0),
        (Atan, -INF, -pi / 2.0),
    ] {
        // Zeros, infinities and NaN are exact; the rest within the 2 units of R-9.6.2.
        if expected == 0.0 || !expected.is_finite() {
            same(math1_64(math, v), expected);
            same32(math1_32(math, v as f32), expected as f32);
        } else {
            assert!(ulps(math1_64(math, v), expected) <= 2, "{math:?}({v})");
            let real = math1_32(math, v as f32);
            assert!(ulps32(real, expected as f32) <= 2, "{math:?}({v}): {real}");
        }
    }
}

#[test]
fn r_9_6_1_atan2_takes_y_and_x() {
    let pi = std::f64::consts::PI;
    for (y, x, expected) in [
        (1.0, 0.0, pi / 2.0),
        (0.0, 1.0, 0.0),
        (0.0, -1.0, pi),
        (-0.0, -1.0, -pi),
        (-1.0, 0.0, -pi / 2.0),
    ] {
        same(math2_64(Math2::Atan2, y, x), expected);
        same32(math2_32(Math2::Atan2, y as f32, x as f32), expected as f32);
    }
}

#[test]
fn r_9_6_3_and_r_6_4_9_powers() {
    for (base, exponent, expected) in [
        (3.0, 2.0, 9.0),
        (2.0, 3.0, 8.0),
        (-2.0, 3.0, -8.0),
        (-2.0, 2.0, 4.0),
        (-2.0, -1.0, -0.5),
        (-8.0, 0.5, NAN),
        (0.0, 0.0, 1.0),
        (NAN, 0.0, 1.0),
        (INF, 0.0, 1.0),
        (-INF, -0.0, 1.0),
        (-0.0, 0.5, 0.0),
        (-INF, 2.0, INF),
        (-INF, 3.0, -INF),
        (-INF, -3.0, -0.0),
        // A negative base and no whole exponent.
        (-INF, 0.5, NAN),
        (-INF, -0.5, NAN),
        (-2.0, INF, NAN),
        (-0.5, -INF, NAN),
        (-2.0, NAN, NAN),
    ] {
        same(math2_64(Math2::Pow, base, exponent), expected);
        let (base, exponent) = (base as f32, exponent as f32);
        same32(math2_32(Math2::Pow, base, exponent), expected as f32);
    }
}

/// A change of the build options or of `libm` shows here. The inputs are ones where the
/// library of the platform gives other bits.
#[test]
fn the_bits_of_some_libm_results() {
    use Math1::*;
    for (math, v, bits) in [
        (Ln, 0.210_937_5, 0xbff8_e62b_0c64_c1a6_u64),
        (Log, 0.164_062_5, 0xbfe9_1ea4_c38d_73bf_u64),
        (Exp, 0.062_5, 0x3ff1_082b_577d_34ee_u64),
        (Sin, 0.109_375, 0x3fbb_f1b7_8568_391e_u64),
        (Cos, 0.390_625, 0x3fed_96e8_2f71_a9dd_u64),
        (Tan, 0.460_937_5, 0x3fdf_c892_6aa9_0062_u64),
        (Asin, 0.335_937_5, 0x3fd5_ed2a_392b_b50f_u64),
        (Acos, 0.125, 0x3ff7_20a3_92c1_d954_u64),
        (Atan, 0.375, 0x3fd6_f619_41e4_def0_u64),
        (Sqrt, 0.7, 0x3fea_c5eb_3f7a_b2f8_u64),
    ] {
        assert_eq!(math1_64(math, v).to_bits(), bits, "{math:?}({v})");
    }
    for (math, v, bits) in [
        (Ln, 0.164_062_5, 0xbfe7_5c6a_u32),
        (Log, 0.265_625, 0xbf13_631c_u32),
        (Exp, 0.117_187_5, 0x3f8f_ea0e_u32),
        (Sin, 0.171_875, 0x3e2f_227e_u32),
        (Cos, 0.843_75, 0x3f2a_2788_u32),
        (Tan, 0.023_437_5, 0x3cc0_0900_u32),
        (Asin, 0.039_062_5, 0x3d20_0a6c_u32),
        (Acos, 0.640_625, 0x3f60_1fbe_u32),
        (Atan, 2.765_625, 0x3f9c_a6d3_u32),
        (Sqrt, 0.7, 0x3f56_2f5a_u32),
    ] {
        assert_eq!(math1_32(math, v).to_bits(), bits, "{math:?}({v})");
    }
    for (math, a, b, bits) in [
        (Math2::Pow, 0.101_562_5, 1.7, 0x3f94_fa27_35b3_741e_u64),
        (Math2::Atan2, 0.054_687_5, 1.7, 0x3fa0_7704_5b2b_884e),
    ] {
        assert_eq!(math2_64(math, a, b).to_bits(), bits, "{math:?}({a})");
    }
    for (math, a, b, bits) in [
        (Math2::Pow, 0.085_937_5, 1.7, 0x3c7c_a812_u32),
        (Math2::Atan2, 0.460_937_5, 1.7, 0x3e87_906f),
    ] {
        assert_eq!(math2_32(math, a, b).to_bits(), bits, "{math:?}({a})");
    }
}

/// The distance in units in the last place. Both NaN is no distance.
fn ulps(a: f64, b: f64) -> u64 {
    if a.is_nan() && b.is_nan() {
        return 0;
    }
    let order = |v: f64| {
        let bits = v.to_bits() as i64;
        if bits < 0 {
            i64::MIN - bits
        } else {
            bits
        }
    };
    order(a).abs_diff(order(b))
}

fn ulps32(a: f32, b: f32) -> u32 {
    if a.is_nan() && b.is_nan() {
        return 0;
    }
    let order = |v: f32| {
        let bits = v.to_bits() as i32;
        if bits < 0 {
            i32::MIN - bits
        } else {
            bits
        }
    };
    order(a).abs_diff(order(b))
}

/// Random bits, so all sizes, and numbers near 1, where most functions have their work.
fn argument(rng: &mut Rng) -> f64 {
    match rng.below(3) {
        0 => f64::from_bits(rng.next()),
        1 => f64::from(f32::from_bits(rng.next() as u32)),
        _ => (rng.below(2_000_001) as f64 - 1_000_000.0) / (1 << rng.below(20)) as f64,
    }
}

/// The power of the platform, with NaN where R-9.6.3 asks for it.
fn pow(base: f64, exponent: f64) -> f64 {
    let infinite_base = base == f64::NEG_INFINITY && exponent.fract() != 0.0;
    if infinite_base || (base < 0.0 && exponent.is_infinite()) {
        NAN
    } else {
        base.powf(exponent)
    }
}

type Reference1 = (Math1, fn(f64) -> f64);
const ONE: [Reference1; 10] = [
    (Math1::Sqrt, f64::sqrt),
    (Math1::Ln, f64::ln),
    (Math1::Log, f64::log10),
    (Math1::Exp, f64::exp),
    (Math1::Sin, f64::sin),
    (Math1::Cos, f64::cos),
    (Math1::Tan, f64::tan),
    (Math1::Asin, f64::asin),
    (Math1::Acos, f64::acos),
    (Math1::Atan, f64::atan),
];

#[test]
fn r_9_6_2_at_most_2_units_from_the_library_of_the_platform() {
    let mut rng = Rng(7);
    for _ in 0..100_000 {
        let v = argument(&mut rng);
        let w = argument(&mut rng);
        let (v32, w32) = (v as f32, w as f32);
        let (dv, dw) = (f64::from(v32), f64::from(w32));
        for (math, reference) in ONE {
            let limit = if math == Math1::Sqrt { 0 } else { 2 };
            let distance = ulps(math1_64(math, v), reference(v));
            assert!(distance <= limit, "{math:?}({v:e}): {distance}");
            // For REAL the LREAL result of the platform is close enough to exact.
            let distance = ulps32(math1_32(math, v32), reference(dv) as f32);
            assert!(distance <= limit as u32, "{math:?}({v32:e}): {distance}");
        }
        for (math, reference) in [
            (Math2::Pow, pow as fn(f64, f64) -> f64),
            (Math2::Atan2, f64::atan2),
        ] {
            let distance = ulps(math2_64(math, v, w), reference(v, w));
            assert!(distance <= 2, "{math:?}({v:e}, {w:e}): {distance}");
            let distance = ulps32(math2_32(math, v32, w32), reference(dv, dw) as f32);
            assert!(distance <= 2, "{math:?}({v32:e}, {w32:e}): {distance}");
        }
    }
}

#[test]
fn no_function_panics_on_any_bits() {
    let mut rng = Rng(11);
    let maths1: &[Math1] = Math1::ALL;
    for _ in 0..200_000 {
        let [a, b, c] = [0; 3].map(|_| f64::from_bits(rng.next()));
        let [x, y, z] = [0; 3].map(|_| f32::from_bits(rng.next() as u32));
        for &math in maths1 {
            std::hint::black_box((math1_64(math, a), math1_32(math, x)));
        }
        for &math in Math2::ALL {
            std::hint::black_box((math2_64(math, a, b), math2_32(math, x, y)));
        }
        for &math in Math3::ALL {
            std::hint::black_box((math3_64(math, a, b, c), math3_32(math, x, y, z)));
        }
        for &w in IntType::ALL {
            std::hint::black_box((f64_to_int(a, w), f32_to_int(x, w)));
        }
        std::hint::black_box((trunc64(a), trunc32(x)));
    }
}
