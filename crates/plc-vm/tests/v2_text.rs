//! Strings, and text to and from numbers, against the tables and examples of the language.

mod v2_rng;

use plc_vm::v2::text::*;
use plc_vm::v2::{Cmp, IntType};
use v2_rng::Rng;

/// The bytes of a `STRING[max]` that holds `chars`.
fn string(chars: &[u8], max: u8) -> Vec<u8> {
    let mut memory = vec![0; usize::from(max) + 1];
    store(&mut memory, max, chars);
    memory
}

/// Calls `f` with these characters as a string of the longest kind.
fn with<R>(chars: &str, f: impl FnOnce(Text) -> R) -> R {
    let memory = string(chars.as_bytes(), 254);
    f(Text::new(&memory, 254))
}

fn made(f: impl FnOnce(&mut Buffer) -> usize) -> String {
    let mut out = [b'?'; 254];
    let len = f(&mut out);
    String::from_utf8(out[..len].to_vec()).unwrap()
}

#[test]
fn a_string_in_memory_has_at_most_its_maximum() {
    for (memory, max, expected) in [
        (&[3, b'a', b'b', b'c', b'd'][..], 4, "abc"),
        (&[0, b'a'], 4, ""),
        (&[200, b'a', b'b', b'c', b'd'], 2, "ab"),
        (&[200, b'a'], 254, "a"),
        (&[1], 4, ""),
        (&[], 4, ""),
    ] {
        assert_eq!(
            Text::new(memory, max).chars(),
            expected.as_bytes(),
            "{memory:?}"
        );
    }
    // It may hold every byte, also 0 (R-4.2.2).
    assert_eq!(Text::new(&[2, 0, 255], 2).chars(), [0, 255]);
}

#[test]
fn r_5_1_3_storing_cuts_off_at_the_end() {
    let mut memory = [9; 6];
    store(&mut memory, 3, b"abcde");
    assert_eq!(memory, [3, b'a', b'b', b'c', 9, 9]);
    store(&mut memory, 3, b"");
    assert_eq!(memory, [0, b'a', b'b', b'c', 9, 9]);
    let mut short = [9; 2];
    store(&mut short, 3, b"abc");
    assert_eq!(short, [1, b'a']);
    store(&mut [], 3, b"abc");
}

#[test]
fn r_9_8_1_the_table_of_the_string_functions() {
    with("ABCDE", |s| {
        with("X", |x| {
            assert_eq!(len(s), 5);
            assert_eq!(made(|o| left(s, 2, o)), "AB");
            assert_eq!(made(|o| right(s, 2, o)), "DE");
            assert_eq!(made(|o| mid(s, 2, 3, o)), "CD");
            // CONCAT(s, 'X', 'Y'), two at a time.
            let first = made(|o| concat(s, x, o));
            let all = with(&first, |f| with("Y", |y| made(|o| concat(f, y, o))));
            assert_eq!(all, "ABCDEXY");
            assert_eq!(made(|o| insert(s, x, 2, o)), "ABXCDE");
            assert_eq!(made(|o| delete(s, 2, 3, o)), "ABE");
            assert_eq!(made(|o| replace(s, x, 2, 3, o)), "ABXE");
            assert_eq!(with("CD", |cd| find(s, cd)), 3);
            assert_eq!(made(|o| copy(s, o)), "ABCDE");
        })
    });
}

#[test]
fn r_9_8_2_and_r_9_8_3_lengths_and_positions_outside_the_string() {
    with("ABCDE", |s| {
        with("X", |x| {
            for l in [i64::MIN, -1, 0] {
                assert_eq!(made(|o| left(s, l, o)), "");
                assert_eq!(made(|o| right(s, l, o)), "");
                assert_eq!(made(|o| mid(s, l, 2, o)), "");
                assert_eq!(made(|o| delete(s, l, 2, o)), "ABCDE");
                assert_eq!(made(|o| replace(s, x, l, 2, o)), "AXBCDE");
            }
            for l in [5, 6, i64::MAX] {
                assert_eq!(made(|o| left(s, l, o)), "ABCDE");
                assert_eq!(made(|o| right(s, l, o)), "ABCDE");
                assert_eq!(made(|o| mid(s, l, 2, o)), "BCDE");
                assert_eq!(made(|o| delete(s, l, 2, o)), "A");
                assert_eq!(made(|o| replace(s, x, l, 2, o)), "AX");
            }
            for p in [i64::MIN, -1, 0, 1] {
                assert_eq!(made(|o| mid(s, 2, p, o)), "AB");
                assert_eq!(made(|o| delete(s, 2, p, o)), "CDE");
                assert_eq!(made(|o| replace(s, x, 2, p, o)), "XCDE");
            }
            // The last character, then after it.
            assert_eq!(made(|o| mid(s, 2, 5, o)), "E");
            assert_eq!(made(|o| delete(s, 2, 5, o)), "ABCD");
            assert_eq!(made(|o| replace(s, x, 2, 5, o)), "ABCDX");
            for p in [6, 7, i64::MAX] {
                assert_eq!(made(|o| mid(s, 2, p, o)), "");
                assert_eq!(made(|o| delete(s, 2, p, o)), "ABCDE");
                assert_eq!(made(|o| replace(s, x, 2, p, o)), "ABCDEX");
            }
        })
    });
}

#[test]
fn r_9_8_4_where_insert_puts_its_text() {
    with("ABC", |s| {
        with("X", |x| {
            for (p, expected) in [
                (i64::MIN, "XABC"),
                (0, "XABC"),
                (1, "AXBC"),
                (2, "ABXC"),
                (3, "ABCX"),
                (4, "ABCX"),
                (i64::MAX, "ABCX"),
            ] {
                assert_eq!(made(|o| insert(s, x, p, o)), expected, "{p}");
            }
        })
    });
}

#[test]
fn r_9_8_5_find() {
    for (a, b, expected) in [
        ("ABCDE", "", 0),
        ("", "", 0),
        ("", "A", 0),
        ("ABCDE", "A", 1),
        ("ABCDE", "E", 5),
        ("ABCDE", "ABCDE", 1),
        ("ABCDE", "ABCDEF", 0),
        ("ABAB", "AB", 1),
        ("ABCDE", "cd", 0),
    ] {
        assert_eq!(with(a, |a| with(b, |b| find(a, b))), expected, "{a} {b}");
    }
}

#[test]
fn r_9_8_6_a_result_has_at_most_254_characters() {
    let long = "a".repeat(200);
    let other = "b".repeat(200);
    with(&long, |a| {
        with(&other, |b| {
            let cut = format!("{long}{}", "b".repeat(54));
            assert_eq!(made(|o| concat(a, b, o)), cut);
            assert_eq!(made(|o| insert(a, b, 200, o)), cut);
            assert_eq!(made(|o| replace(a, b, 0, 201, o)), cut);
            assert_eq!(
                made(|o| insert(a, b, 0, o)),
                format!("{other}{}", "a".repeat(54))
            );
        })
    });
}

#[test]
fn r_6_6_5_strings_compare_byte_by_byte() {
    use Cmp::*;
    // Then Eq, Ne, Lt, Le, Gt, Ge.
    let less = [false, true, true, true, false, false];
    let equal = [true, false, false, true, false, true];
    let more = [false, true, false, false, true, true];
    for (a, b, expected) in [
        ("ab", "abc", less),
        ("B", "a", less),
        ("abc", "ab", more),
        ("", "a", less),
        ("", "", equal),
        ("abc", "abc", equal),
        ("b", "abc", more),
        ("é", "z", more),
    ] {
        for (cmp, expected) in [Eq, Ne, Lt, Le, Gt, Ge].into_iter().zip(expected) {
            let got = with(a, |a| with(b, |b| compare(cmp, a, b)));
            assert_eq!(got, expected, "{a} {cmp:?} {b}");
        }
    }
    // The maximum lengths don't matter.
    let (short, long) = (string(b"ab", 2), string(b"ab", 200));
    assert!(compare(Eq, Text::new(&short, 2), Text::new(&long, 200)));
}

#[test]
fn r_5_3_11_booleans_and_integers_to_text() {
    assert_eq!(made(|o| bool_to_str(true, o)), "TRUE");
    assert_eq!(made(|o| bool_to_str(false, o)), "FALSE");
    for (v, unsigned, expected) in [
        (-5, false, "-5"),
        (0, false, "0"),
        (0, true, "0"),
        (-128, false, "-128"),
        (127, false, "127"),
        (255, false, "255"),
        (-32768, false, "-32768"),
        (32767, false, "32767"),
        (65535, false, "65535"),
        (-2_147_483_648, false, "-2147483648"),
        (2_147_483_647, false, "2147483647"),
        (4_294_967_295, false, "4294967295"),
        (i64::MIN, false, "-9223372036854775808"),
        (i64::MAX, false, "9223372036854775807"),
        (i64::MIN, true, "9223372036854775808"),
        (-1, true, "18446744073709551615"),
    ] {
        assert_eq!(made(|o| int_to_str(v, unsigned, o)), expected);
    }
}

#[test]
fn r_5_3_12_the_table_of_real_to_text() {
    for (v, expected) in [
        (0.1, "0.1"),
        (100.0, "100.0"),
        (-0.0, "-0.0"),
        (0.0, "0.0"),
        (1.0e16, "1.0E16"),
        (0.00005, "5.0E-5"),
        (f64::INFINITY, "INF"),
        (f64::NEG_INFINITY, "-INF"),
        (f64::NAN, "NAN"),
        (-f64::NAN, "NAN"),
        (1.0, "1.0"),
        (-1.5, "-1.5"),
        (123.456, "123.456"),
        (0.000_123, "0.000123"),
        (0.0001, "0.0001"),
        (0.000_099_999, "9.9999E-5"),
        (-1.25e-7, "-1.25E-7"),
        (1.0e15, "1000000000000000.0"),
        (1.25e17, "1.25E17"),
    ] {
        assert_eq!(made(|o| f64_to_str(v, o)), expected, "LREAL {v:e}");
        assert_eq!(made(|o| f32_to_str(v as f32, o)), expected, "REAL {v:e}");
    }
}

#[test]
fn r_5_3_12_at_the_limits_of_the_form_without_exponent() {
    for (v, expected) in [
        (1.0e-4_f64.next_down(), "9.999999999999999E-5"),
        (1.0e-4, "0.0001"),
        (1.0e-4_f64.next_up(), "0.00010000000000000002"),
        (1.0e16_f64.next_down(), "9999999999999998.0"),
        (1.0e16, "1.0E16"),
        (1.0e16_f64.next_up(), "1.0000000000000002E16"),
        (-1.234_567_890_123_456_7e-4, "-0.00012345678901234567"),
        (-f64::MAX, "-1.7976931348623157E308"),
        (-f64::MIN_POSITIVE, "-2.2250738585072014E-308"),
        (f64::from_bits(1), "5.0E-324"),
        (9_007_199_254_740_993.0, "9007199254740992.0"),
    ] {
        assert_eq!(made(|o| f64_to_str(v, o)), expected);
    }
    for (v, expected) in [
        (1.0e-4_f32.next_down(), "9.999999E-5"),
        // The nearest REAL to 1.0E-4 lies below it, but its shortest digits don't.
        (1.0e-4, "0.0001"),
        (1.0e16_f32.next_down(), "9999999000000000.0"),
        (1.0e16, "1.0E16"),
        (f32::MAX, "3.4028235E38"),
        (f32::from_bits(1), "1.0E-45"),
        (16_777_217.0, "16777216.0"),
    ] {
        assert_eq!(made(|o| f32_to_str(v, o)), expected);
    }
}

/// The form of R-5.3.12 for a finite value, and the length of R-5.2.3.
fn check_form(text: &str, zero_or_in_range: bool) {
    assert!(text.len() <= 24, "{text}");
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let unsigned = text.strip_prefix('-').unwrap_or(text);
    let (mantissa, exponent) = match unsigned.split_once('E') {
        Some((m, e)) => (m, Some(e)),
        None => (unsigned, None),
    };
    let (whole, fraction) = mantissa.split_once('.').expect(text);
    assert!(digits(whole) && digits(fraction), "{text}");
    match exponent {
        Some(e) => {
            assert!(digits(e.strip_prefix('-').unwrap_or(e)), "{text}");
            assert!(whole.len() == 1 && whole != "0", "{text}");
            assert!(!zero_or_in_range, "{text}");
        }
        None => assert!(zero_or_in_range, "{text}"),
    }
}

/// Half of the values are any bits, half lie around the range without exponent.
#[test]
fn r_5_3_12_text_reads_back_as_the_same_lreal() {
    let mut rng = Rng(1);
    for i in 0..300_000 {
        let v = if i % 2 == 0 {
            f64::from_bits(rng.next())
        } else {
            (rng.next() as i64 as f64) / 10f64.powi(rng.below(26) as i32)
        };
        if !v.is_finite() {
            continue;
        }
        let text = made(|o| f64_to_str(v, o));
        check_form(&text, v == 0.0 || (1.0e-4..1.0e16).contains(&v.abs()));
        let back = with(&text, str_to_f64);
        assert_eq!(back.to_bits(), v.to_bits(), "{v:e} as {text}");
    }
}

#[test]
fn r_5_3_12_text_reads_back_as_the_same_real() {
    let mut rng = Rng(2);
    for i in 0..300_000 {
        let v = if i % 2 == 0 {
            f32::from_bits(rng.next() as u32)
        } else {
            (rng.next() as i64 as f64 / 10f64.powi(rng.below(26) as i32)) as f32
        };
        if !v.is_finite() {
            continue;
        }
        let text = made(|o| f32_to_str(v, o));
        check_form(&text, v == 0.0 || (1.0e-4..1.0e16).contains(&v.abs()));
        let back = with(&text, str_to_f32);
        assert_eq!(back.to_bits(), v.to_bits(), "{v:e} as {text}");
    }
}

#[test]
fn r_5_3_13_text_to_integer() {
    use IntType::*;
    for (text, ty, expected) in [
        (" -12 ", I16, -12),
        ("12x", I16, 0),
        ("", I16, 0),
        ("40000", I16, 0),
        ("   ", I16, 0),
        ("+7", I16, 7),
        ("-", I16, 0),
        ("+", I16, 0),
        ("+-1", I16, 0),
        ("1 2", I16, 0),
        ("- 1", I16, 0),
        ("\t1", I16, 0),
        ("1\n", I16, 0),
        ("1.0", I16, 0),
        ("1e2", I16, 0),
        ("16#10", I16, 0),
        ("1_000", I16, 0),
        ("00000000000000000000000000000000000000000012", I16, 12),
        ("-0", U8, 0),
        ("+255", U8, 255),
        ("-1", U64, 0),
    ] {
        assert_eq!(
            with(text, |s| str_to_int(s, ty)),
            expected,
            "{text:?} {ty:?}"
        );
    }
}

#[test]
fn r_5_3_13_at_the_limits_of_every_integer_type() {
    use IntType::*;
    for (ty, low, high) in [
        (I8, -128i128, 127i128),
        (U8, 0, 255),
        (I16, -32768, 32767),
        (U16, 0, 65535),
        (I32, -2_147_483_648, 2_147_483_647),
        (U32, 0, 4_294_967_295),
        (I64, -9_223_372_036_854_775_808, 9_223_372_036_854_775_807),
        (U64, 0, 18_446_744_073_709_551_615),
    ] {
        for (number, expected) in [
            (low - 1, 0),
            (low, low),
            (low + 1, low + 1),
            (high - 1, high - 1),
            (high, high),
            (high + 1, 0),
        ] {
            let got = with(&number.to_string(), |s| str_to_int(s, ty));
            assert_eq!(got, expected as i64, "{number} {ty:?}");
        }
        for huge in ["9".repeat(254), format!("-{}", "9".repeat(253))] {
            assert_eq!(with(&huge, |s| str_to_int(s, ty)), 0);
        }
    }
}

#[test]
fn r_5_3_13_text_to_real() {
    for (text, expected) in [
        ("1", 1.0),
        (" -12 ", -12.0),
        ("+1.5", 1.5),
        ("1.5e2", 150.0),
        ("1.5E+2", 150.0),
        ("15E-1", 1.5),
        ("0.1", 0.1),
        ("-0.0", -0.0),
        ("007", 7.0),
        ("", 0.0),
        (" ", 0.0),
        ("12x", 0.0),
        ("1.", 0.0),
        (".5", 0.0),
        ("-.5", 0.0),
        ("1.e5", 0.0),
        ("1e", 0.0),
        ("1e+", 0.0),
        ("e5", 0.0),
        ("1.2.3", 0.0),
        ("1e1.5", 0.0),
        ("--1", 0.0),
        ("1 .5", 0.0),
        ("\t1", 0.0),
        ("1,5", 0.0),
        ("inf", 0.0),
        ("INF", 0.0),
        ("-INF", 0.0),
        ("NAN", 0.0),
        ("infinity", 0.0),
        ("0x10", 0.0),
        ("1e999999999999999999999", 0.0),
        ("-1e999", 0.0),
        ("1e-999999999999999999999", 0.0),
    ] {
        let lreal = with(text, str_to_f64);
        assert_eq!(lreal.to_bits(), f64::to_bits(expected), "{text:?}");
        let real = with(text, str_to_f32);
        assert_eq!(real.to_bits(), f32::to_bits(expected as f32), "{text:?}");
    }
}

#[test]
fn r_5_3_13_above_the_range_and_rounded_once() {
    // Above the range of REAL, but not of LREAL.
    assert_eq!(with("1e39", str_to_f32), 0.0);
    assert_eq!(with("1e39", str_to_f64), 1.0e39);
    assert_eq!(with("-1.8e308", str_to_f64), 0.0);
    // A little above the largest REAL still rounds to it; halfway to the next one doesn't.
    assert_eq!(with("3.4028235677e38", str_to_f32), f32::MAX);
    assert_eq!(with("3.4028235678e38", str_to_f32), 0.0);
    // Reading as LREAL first would round this down.
    assert_eq!(
        with("1.000000059604644775390626", str_to_f32),
        1.0f32.next_up()
    );
    let long = format!("1{}e-250", "0".repeat(248));
    assert_eq!(with(&long, str_to_f64), 0.01);
}

#[test]
fn r_5_3_14_text_to_bool() {
    for text in ["TRUE", "true", "TrUe", "1", "  true  ", " 1 "] {
        assert!(with(text, str_to_bool), "{text:?}");
    }
    for text in [
        "", "FALSE", "0", "01", "1.0", "TRUE1", "T", "\tTRUE", "YES", "2",
    ] {
        assert!(!with(text, str_to_bool), "{text:?}");
    }
}

/// Any memory, any maximum, any length and position.
#[test]
fn no_function_panics_on_any_memory() {
    let mut rng = Rng(5);
    let chars = b"01 9+-.eEinftruXY";
    for _ in 0..100_000 {
        let memories: [Vec<u8>; 2] = [0, 1].map(|_| {
            let len = rng.below(300) as usize;
            (0..len)
                .map(|_| match rng.below(4) {
                    0 => rng.next() as u8,
                    _ => chars[rng.below(chars.len() as u64) as usize],
                })
                .collect()
        });
        let [a, b] = [&memories[0], &memories[1]].map(|m| Text::new(m, rng.next() as u8));
        let small = rng.below(600) as i64 - 300;
        let [l, p] = [0, 1].map(|_| match rng.below(3) {
            0 => rng.next() as i64,
            _ => small,
        });
        let mut out = [0; 254];
        for len in [
            copy(a, &mut out),
            left(a, l, &mut out),
            right(a, l, &mut out),
            mid(a, l, p, &mut out),
            delete(a, l, p, &mut out),
            replace(a, b, l, p, &mut out),
            insert(a, b, p, &mut out),
            concat(a, b, &mut out),
            int_to_str(l, p < 0, &mut out),
            f32_to_str(f32::from_bits(l as u32), &mut out),
            f64_to_str(f64::from_bits(rng.next()), &mut out),
        ] {
            assert!(len <= 254);
        }
        let mut target = [0; 40];
        store(
            &mut target[..rng.below(40) as usize],
            rng.next() as u8,
            a.chars(),
        );
        std::hint::black_box((len(a), find(a, b), compare(Cmp::Lt, a, b)));
        std::hint::black_box((str_to_bool(a), str_to_f32(a), str_to_f64(a)));
        for &ty in IntType::ALL {
            std::hint::black_box(str_to_int(a, ty));
        }
    }
}
