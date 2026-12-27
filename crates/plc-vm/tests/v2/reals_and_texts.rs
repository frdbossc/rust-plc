//! That the instructions for reals, strings and standard blocks take their operands in the right
//! order and give the right result. The functions behind them have their own tests.

use std::sync::Arc;

use plc_vm::v2::{verify, Block, Cmp, IntType, IoBytes, Machine, Math1, Math2, Math3, MemType, Op};

use crate::builder::{load, store, Builder};

const LINT: MemType = MemType::I64;

fn start(b: Builder) -> Machine {
    let program = b.build();
    if let Err(e) = verify(&program) {
        panic!("{e}\n{program}");
    }
    Machine::new(Arc::new(program))
}

fn scan(machine: &mut Machine) {
    machine.scan(10_000_000, &mut IoBytes::default()).unwrap();
}

/// One value on the stack.
#[derive(Copy, Clone, Debug)]
enum V {
    B(bool),
    I(i64),
    F(f32),
    D(f64),
}
use V::{B, D, F, I};

impl V {
    fn push(self, b: &mut Builder) {
        let op = match self {
            B(value) => Op::PushB { value },
            I(v) => Op::PushI64 {
                number: b.number(v as u64),
            },
            F(v) => Op::PushF { bits: v.to_bits() },
            D(v) => Op::PushD {
                number: b.number(v.to_bits()),
            },
        };
        b.op(op);
    }

    fn ty(self) -> MemType {
        match self {
            B(_) => MemType::Bool,
            I(_) => LINT,
            F(_) => MemType::F32,
            D(_) => MemType::F64,
        }
    }

    fn bits(self) -> u64 {
        match self {
            B(v) => v.into(),
            I(v) => v as u64,
            F(v) => v.to_bits().into(),
            D(v) => v.to_bits(),
        }
    }
}

/// The result has the type of `expected`, and exactly its bits.
fn check(op: Op, operands: &[V], expected: V) {
    let mut b = Builder::new();
    let result = b.var(&[0; 8]);
    operands.iter().for_each(|v| v.push(&mut b));
    b.op(op).op(store(expected.ty(), result)).op(Op::Ret);
    let mut machine = start(b);
    scan(&mut machine);
    let bytes = &machine.data()[result as usize..][..8];
    let bits = u64::from_le_bytes(bytes.try_into().unwrap());
    assert_eq!(bits, expected.bits(), "{op} {operands:?}: not {expected:?}");
}

#[test]
fn reals() {
    let f1 = |math, a: f32, r: f32| check(Op::Math1F { math }, &[F(a)], F(r));
    let d1 = |math, a: f64, r: f64| check(Op::Math1D { math }, &[D(a)], D(r));
    f1(Math1::Neg, 1.5, -1.5);
    d1(Math1::Neg, 0.0, -0.0);
    f1(Math1::Sqrt, 2.0, 2f32.sqrt());
    d1(Math1::Sqrt, 2.0, 2f64.sqrt());
    f1(Math1::Exp, 0.0, 1.0);
    d1(Math1::Cos, 0.0, 1.0);

    for (math, a, b, r) in [
        (Math2::Add, 0.1, 0.2, 0.1 + 0.2),
        (Math2::Sub, 1.0, 3.0, -2.0),
        (Math2::Mul, 0.1, 3.0, 0.1 * 3.0),
        (Math2::Div, 1.0, 4.0, 0.25),
        (Math2::Div, 1.0, 0.0, f64::INFINITY),
        (Math2::Min, 1.0, 2.0, 1.0),
        (Math2::Max, 1.0, 2.0, 2.0),
        (Math2::Pow, 2.0, 3.0, 8.0),
        // Y and X: 0 straight to the right, not up.
        (Math2::Atan2, 0.0, 1.0, 0.0),
    ] {
        check(Op::Math2D { math }, &[D(a), D(b)], D(r));
    }
    check(
        Op::Math2F { math: Math2::Add },
        &[F(0.1), F(0.2)],
        F(0.1 + 0.2),
    );
    check(Op::Math2F { math: Math2::Sub }, &[F(1.0), F(3.0)], F(-2.0));
    check(Op::Math2F { math: Math2::Pow }, &[F(2.0), F(3.0)], F(8.0));

    let three = |math, [a, b, c]: [f32; 3], r: f32| {
        check(Op::Math3F { math }, &[F(a), F(b), F(c)], F(r));
        let [a, b, c, r] = [a, b, c, r].map(f64::from);
        check(Op::Math3D { math }, &[D(a), D(b), D(c)], D(r));
    };
    three(Math3::Limit, [1.0, 9.0, 5.0], 5.0);
    three(Math3::Limit, [1.0, 0.0, 5.0], 1.0);
    three(Math3::Norm, [10.0, 15.0, 30.0], 0.25);
    three(Math3::Scale, [10.0, 0.25, 30.0], 15.0);

    for (cmp, r) in [(Cmp::Lt, true), (Cmp::Ge, false), (Cmp::Ne, true)] {
        check(Op::CmpF { cmp }, &[F(1.0), F(2.0)], B(r));
        check(Op::CmpD { cmp }, &[D(1.0), D(2.0)], B(r));
    }
}

/// Between integers and reals, as in section 5.3 of `docs/language.md`.
#[test]
fn integers_and_reals() {
    let to_f = |unsigned, v, r| check(Op::IToF { unsigned }, &[I(v)], F(r));
    let to_d = |unsigned, v, r| check(Op::IToD { unsigned }, &[I(v)], D(r));
    // To the nearest one, and halfway to an even last bit.
    to_f(false, 16_777_217, 16_777_216.0);
    to_f(false, 16_777_219, 16_777_220.0);
    to_f(false, -16_777_217, -16_777_216.0);
    // Once from 64 bits. Through an LREAL it would be 2^60.
    to_f(
        false,
        (1 << 60) + (1 << 36) + 1,
        1_152_921_642_045_800_448.0,
    );
    to_d(false, (1 << 53) + 1, 9_007_199_254_740_992.0);
    to_d(false, -5, -5.0);
    to_f(true, -1, 18_446_744_073_709_551_616.0);
    to_d(true, i64::MIN, 9_223_372_036_854_775_808.0);

    check(Op::FToD, &[F(0.1)], D(0.1f32.into()));
    check(Op::DToF, &[D(0.1)], F(0.1));
    check(Op::DToF, &[D(1.0e39)], F(f32::INFINITY));
    check(Op::DToF, &[D(-1.0e300)], F(f32::NEG_INFINITY));
    // Halfway between two REALs: the even one.
    check(Op::DToF, &[D(16_777_217.0)], F(16_777_216.0));

    let ty = IntType::I16;
    check(Op::FToI { ty }, &[F(2.5)], I(2));
    check(Op::DToI { ty }, &[D(3.5)], I(4));
    check(Op::DToI { ty }, &[D(1.0e10)], I(32_767));
    check(Op::DToI { ty }, &[D(f64::NAN)], I(0));
    let ty = IntType::U64;
    check(Op::DToI { ty }, &[D(1.0e30)], I(-1));
    check(Op::FTrunc, &[F(-2.7)], I(-2));
    check(Op::DTrunc, &[D(2.7)], I(2));
}

/// TIME to and from numbers, made from several instructions.
#[test]
fn times() {
    let ty = IntType::I64;
    let ms = 1_000_000;
    // TIME_TO_DINT(T#1.9ms)
    check(Op::Div { ty }, &[I(1_900_000), I(ms)], I(1));
    check(Op::Div { ty }, &[I(-1_900_000), I(ms)], I(-1));
    // INT_TO_TIME(1500)
    check(Op::Mul { ty }, &[I(1_500), I(ms)], I(1_500_000_000));
    check(Op::Mul { ty }, &[I(i64::MAX), I(ms)], I(-ms));
}

/// The table of R-9.8.1, with the operands of each instruction.
#[test]
fn strings() {
    let text = |make: fn(&mut Builder, [u32; 3]), expected: &str| {
        let mut b = Builder::new();
        let s = b.text(10, "ABCDE");
        let x = b.text(5, "X");
        let target = b.text(20, "????????");
        make(&mut b, [s, x, target]);
        b.op(Op::Ret);
        let mut machine = start(b);
        scan(&mut machine);
        let [len, rest @ ..] = &machine.data()[target as usize..] else {
            unreachable!()
        };
        let found = &rest[..usize::from(*len)];
        assert_eq!(std::str::from_utf8(found), Ok(expected));
    };
    fn addr(b: &mut Builder, at: u32) {
        b.op(Op::Addr { at });
    }
    fn push(b: &mut Builder, values: &[i32]) {
        b.ops(values.iter().map(|&value| Op::PushI { value }));
    }
    text(
        |b, [s, _, t]| {
            addr(b, s);
            addr(b, t);
            b.op(Op::StrCopy { dst: 20, src: 10 });
        },
        "ABCDE",
    );
    text(
        |b, [s, _, t]| {
            addr(b, s);
            addr(b, t);
            b.op(Op::StrCopy { dst: 3, src: 10 });
        },
        "ABC",
    );
    text(
        |b, [s, _, t]| {
            addr(b, s);
            push(b, &[2]);
            addr(b, t);
            b.op(Op::StrLeft { dst: 20, src: 10 });
        },
        "AB",
    );
    text(
        |b, [s, _, t]| {
            addr(b, s);
            push(b, &[2]);
            addr(b, t);
            b.op(Op::StrRight { dst: 20, src: 10 });
        },
        "DE",
    );
    // L is 2, P is 3.
    text(
        |b, [s, _, t]| {
            addr(b, s);
            push(b, &[2, 3]);
            addr(b, t);
            b.op(Op::StrMid { dst: 20, src: 10 });
        },
        "CD",
    );
    text(
        |b, [s, _, t]| {
            addr(b, s);
            push(b, &[2, 3]);
            addr(b, t);
            b.op(Op::StrDelete { dst: 20, src: 10 });
        },
        "ABE",
    );
    text(
        |b, [s, x, t]| {
            addr(b, s);
            addr(b, x);
            addr(b, t);
            b.op(Op::StrConcat {
                dst: 20,
                a: 10,
                b: 5,
            });
        },
        "ABCDEX",
    );
    text(
        |b, [s, x, t]| {
            addr(b, s);
            addr(b, x);
            push(b, &[2]);
            addr(b, t);
            b.op(Op::StrInsert {
                dst: 20,
                a: 10,
                b: 5,
            });
        },
        "ABXCDE",
    );
    text(
        |b, [s, x, t]| {
            addr(b, s);
            addr(b, x);
            push(b, &[2, 3]);
            addr(b, t);
            b.op(Op::StrReplace {
                dst: 20,
                a: 10,
                b: 5,
            });
        },
        "ABXE",
    );
    // The target is a source too.
    text(
        |b, [s, _, t]| {
            for (from, to) in [(s, t), (t, t)] {
                addr(b, from);
                addr(b, s);
                addr(b, to);
                b.op(Op::StrConcat {
                    dst: 20,
                    a: 10,
                    b: 10,
                });
            }
        },
        "ABCDEABCDEABCDE",
    );

    let to_text = |value: V, op: Op, expected: &str| {
        let mut b = Builder::new();
        let target = b.text(24, "");
        value.push(&mut b);
        b.op(Op::Addr { at: target }).op(op).op(Op::Ret);
        let mut machine = start(b);
        scan(&mut machine);
        let bytes = &machine.data()[target as usize..];
        assert_eq!(bytes[1..=usize::from(bytes[0])], *expected.as_bytes());
    };
    let dst = 24;
    to_text(
        I(-5),
        Op::IToStr {
            dst,
            unsigned: false,
        },
        "-5",
    );
    to_text(
        I(-1),
        Op::IToStr {
            dst,
            unsigned: true,
        },
        "18446744073709551615",
    );
    to_text(B(true), Op::BToStr { dst }, "TRUE");
    to_text(F(0.1), Op::FToStr { dst }, "0.1");
    to_text(D(1.0e16), Op::DToStr { dst }, "1.0E16");
}

#[test]
fn values_of_strings() {
    let check = |a: &str, b: Option<&str>, op: Op, expected: V| {
        let mut builder = Builder::new();
        let result = builder.var(&[0; 8]);
        for text in [Some(a), b].into_iter().flatten() {
            let at = builder.text(10, text);
            builder.op(Op::Addr { at });
        }
        builder.op(op).op(store(expected.ty(), result)).op(Op::Ret);
        let mut machine = start(builder);
        scan(&mut machine);
        let bytes = &machine.data()[result as usize..][..8];
        let bits = u64::from_le_bytes(bytes.try_into().unwrap());
        assert_eq!(bits, expected.bits(), "{op} {a} {b:?}");
    };
    let less = Op::StrCmp {
        cmp: Cmp::Lt,
        a: 10,
        b: 10,
    };
    check("ab", Some("abc"), less, B(true));
    check("a", Some("B"), less, B(false));
    check("ABCDE", Some("CD"), Op::StrFind { a: 10, b: 10 }, I(3));
    check("ABCDE", None, Op::StrLen { src: 10 }, I(5));
    // A maximum length below the length byte.
    check("ABCDE", None, Op::StrLen { src: 3 }, I(3));
    let ty = IntType::I16;
    check(" -12 ", None, Op::StrToI { src: 10, ty }, I(-12));
    check("40000", None, Op::StrToI { src: 10, ty }, I(0));
    check("true", None, Op::StrToB { src: 10 }, B(true));
    check("0.1", None, Op::StrToF { src: 10 }, F(0.1));
    check("0.1", None, Op::StrToD { src: 10 }, D(0.1));
}

/// A `TON` with 20 ms in scans of 10 ms, and an `R_TRIG` next to it.
#[test]
fn standard_blocks_use_the_program_time() {
    let mut b = Builder::new();
    let ton = b.var(&[0; 32]);
    let edge = b.var(&[0; 3]);
    let input = b.var(&[0]);
    let pt = b.number(20_000_000);
    let offset = |name| Block::Ton.offset(name).unwrap();
    b.op(load(MemType::Bool, input))
        .op(store(MemType::Bool, ton + offset("IN")));
    b.op(Op::PushI64 { number: pt })
        .op(store(LINT, ton + offset("PT")));
    b.op(Op::Addr { at: ton })
        .op(Op::RunBlock { block: Block::Ton });
    b.op(load(MemType::Bool, input))
        .op(store(MemType::Bool, edge));
    b.op(Op::Addr { at: edge }).op(Op::RunBlock {
        block: Block::RTrig,
    });
    b.op(Op::Ret);
    let mut machine = start(b);
    for (on, q, et, is_edge) in [
        (0, 0, 0, 0),
        (1, 0, 0, 1),
        (1, 0, 10, 0),
        (1, 1, 20, 0),
        (1, 1, 20, 0),
        (0, 0, 0, 0),
        (1, 0, 0, 1),
    ] {
        assert!(machine.write(input, &[on]));
        scan(&mut machine);
        let data = machine.data();
        let time = &data[(ton + offset("ET")) as usize..][..8];
        let time = i64::from_le_bytes(time.try_into().unwrap());
        let found = (data[(ton + offset("Q")) as usize], time / 1_000_000);
        assert_eq!((found, data[edge as usize + 1]), ((q, et), is_edge));
    }
}
