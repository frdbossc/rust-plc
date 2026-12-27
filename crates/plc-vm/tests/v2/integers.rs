//! Every integer instruction against a calculation in 128 bits, and the tables of chapters 5, 6
//! and 9 of `docs/language.md`.

use std::sync::Arc;

use plc_vm::v2::{verify, Cmp, IntType, IoBytes, Machine, MemType, Op, VmError};

use crate::builder::{load, store, Builder};
use crate::Rng;

/// Loads its operands from variables, runs one instruction and stores what it leaves.
struct Runner {
    machine: Machine,
    operands: Vec<u32>,
    result: u32,
}

impl Runner {
    /// `inputs` and `output` are how the operands and the result stand in the memory.
    fn new(inputs: &[MemType], op: Op, output: MemType) -> Self {
        let mut b = Builder::new();
        let operands: Vec<_> = inputs.iter().map(|_| b.var(&[0; 8])).collect();
        let result = b.var(&[0; 8]);
        b.ops(inputs.iter().zip(&operands).map(|(ty, at)| load(*ty, *at)));
        b.op(op).op(store(output, result)).op(Op::Ret);
        let program = b.build();
        verify(&program).unwrap();
        Self {
            machine: Machine::new(Arc::new(program)),
            operands,
            result,
        }
    }

    fn run(&mut self, operands: &[i64]) -> Result<i64, VmError> {
        for (at, value) in self.operands.iter().zip(operands) {
            assert!(self.machine.write(*at, &value.to_le_bytes()));
        }
        let scan = self.machine.scan(0, &mut IoBytes::default());
        scan.map_err(|fault| fault.error)?;
        let bytes = &self.machine.data()[self.result as usize..][..8];
        Ok(i64::from_le_bytes(bytes.try_into().unwrap()))
    }
}

/// `op` with integers of 64 bits, which gives another one.
fn ints(count: usize, op: Op) -> Runner {
    Runner::new(&vec![MemType::I64; count], op, MemType::I64)
}

/// The number that a place of the stack stands for.
fn number(v: i64, ty: IntType) -> i128 {
    match ty {
        IntType::U64 => i128::from(v as u64),
        _ => i128::from(v),
    }
}

/// The number modulo 2 to the power of the bits of the type, in the range of the type.
fn modulo(v: i128, ty: IntType) -> i64 {
    let size = 1i128 << ty.bits();
    let rest = v.rem_euclid(size);
    let rest = if ty.is_signed() && rest >= size / 2 {
        rest - size
    } else {
        rest
    };
    rest as i64
}

fn limits(ty: IntType) -> (i128, i128) {
    let size = 1i128 << ty.bits();
    if ty.is_signed() {
        (-size / 2, size / 2 - 1)
    } else {
        (0, size - 1)
    }
}

/// The values of a type where something can go wrong, and some others.
fn edges(ty: IntType) -> Vec<i64> {
    let (low, high) = limits(ty);
    let mut rng = Rng(u64::from(ty.bits()));
    let near = (-3..=3).chain([7, 10, 63, 64, 65]);
    let mut values: Vec<i128> = near
        .flat_map(|v| [v, low + v, high + v, high / 2 + v, high / 3 + v])
        .chain((0..8).map(|_| number(modulo(rng.next().into(), ty), ty)))
        .filter(|v| (low..=high).contains(v))
        .collect();
    values.sort();
    values.dedup();
    values.into_iter().map(|v| v as i64).collect()
}

/// 0 and 1 for a BOOL.
fn flag(v: bool) -> i64 {
    i64::from(v)
}

#[test]
fn arithmetic_with_two_operands() {
    type Make = fn(IntType) -> Op;
    type Model = fn(i128, i128) -> Option<i128>;
    let cases: [(Make, Model); 5] = [
        (|ty| Op::Add { ty }, |a, b| Some(a + b)),
        (|ty| Op::Sub { ty }, |a, b| Some(a - b)),
        (
            |ty| Op::Mul { ty },
            // 2^64 - 1 times itself doesn't fit, but its low bits are right.
            |a, b| Some(a.wrapping_mul(b)),
        ),
        (|ty| Op::Div { ty }, |a, b| (b != 0).then(|| a / b)),
        (|ty| Op::Mod { ty }, |a, b| (b != 0).then(|| a % b)),
    ];
    for &ty in IntType::ALL {
        for (op, model) in cases {
            let mut runner = ints(2, op(ty));
            for a in edges(ty) {
                for b in edges(ty) {
                    let expected = model(number(a, ty), number(b, ty))
                        .map(|v| modulo(v, ty))
                        .ok_or(VmError::DivisionByZero);
                    assert_eq!(runner.run(&[a, b]), expected, "{} {a} {b}", op(ty));
                }
            }
        }
    }
}

#[test]
fn arithmetic_with_one_operand() {
    for &ty in IntType::ALL {
        let (low, high) = limits(ty);
        let mut neg = ints(1, Op::Neg { ty });
        let mut abs = ints(1, Op::Abs { ty });
        let mut not = ints(1, Op::NotI { ty });
        for v in edges(ty) {
            let n = number(v, ty);
            assert_eq!(neg.run(&[v]), Ok(modulo(-n, ty)), "NEG {ty:?} {v}");
            assert_eq!(abs.run(&[v]), Ok(modulo(n.abs(), ty)), "ABS {ty:?} {v}");
            // All bits turned around: the values of the type in the opposite order.
            assert_eq!(
                not.run(&[v]),
                Ok(modulo(low + high - n, ty)),
                "NOT {ty:?} {v}"
            );
        }
    }
}

#[test]
fn from_every_type_to_every_other() {
    for &to in IntType::ALL {
        let mut wrap = ints(1, Op::Wrap { ty: to });
        for &from in IntType::ALL {
            for v in edges(from) {
                let expected = modulo(number(v, from), to);
                assert_eq!(wrap.run(&[v]), Ok(expected), "{from:?} to {to:?}: {v}");
            }
        }
    }
}

#[test]
fn comparing_and_choosing() {
    for &ty in IntType::ALL {
        let unsigned = ty == IntType::U64;
        for &cmp in Cmp::ALL {
            let op = Op::CmpI { cmp, unsigned };
            let mut runner = Runner::new(&[MemType::I64; 2], op, MemType::Bool);
            for a in edges(ty) {
                for b in edges(ty) {
                    let (x, y) = (number(a, ty), number(b, ty));
                    let expected = match cmp {
                        Cmp::Eq => x == y,
                        Cmp::Ne => x != y,
                        Cmp::Lt => x < y,
                        Cmp::Le => x <= y,
                        Cmp::Gt => x > y,
                        Cmp::Ge => x >= y,
                    };
                    assert_eq!(runner.run(&[a, b]), Ok(flag(expected)), "{op} {a} {b}");
                }
            }
        }
        let mut min = ints(2, Op::MinI { unsigned });
        let mut max = ints(2, Op::MaxI { unsigned });
        let mut limit = ints(3, Op::LimitI { unsigned });
        for a in edges(ty) {
            for b in edges(ty) {
                let (x, y) = (number(a, ty), number(b, ty));
                assert_eq!(min.run(&[a, b]), Ok(x.min(y) as i64), "MIN {ty:?} {a} {b}");
                assert_eq!(max.run(&[a, b]), Ok(x.max(y) as i64), "MAX {ty:?} {a} {b}");
                for c in edges(ty).into_iter().step_by(3) {
                    // LIMIT(MN, IN, MX) is MIN(MAX(IN, MN), MX), also when MN is above MX.
                    let expected = y.max(x).min(number(c, ty)) as i64;
                    assert_eq!(limit.run(&[a, b, c]), Ok(expected), "{ty:?} {a} {b} {c}");
                }
            }
        }
    }
}

#[test]
fn bit_strings() {
    for &ty in IntType::ALL {
        let bits = ty.bits() as i128;
        let size = 1i128 << bits;
        let counts = [
            i64::MIN,
            -9,
            -1,
            0,
            1,
            2,
            7,
            8,
            9,
            15,
            16,
            17,
            31,
            32,
            33,
            63,
            64,
            65,
            1000,
            i64::from(i32::MAX),
            i64::MAX,
        ];
        let mut shl = ints(2, Op::Shl { ty });
        let mut shr = ints(2, Op::Shr { ty });
        let mut rol = ints(2, Op::Rol { ty });
        let mut ror = ints(2, Op::Ror { ty });
        for v in edges(ty) {
            // The bits as a number without a sign.
            let n = number(v, ty).rem_euclid(size);
            for count in counts {
                let shift = i128::from(count).clamp(0, bits);
                let expected = if shift == bits { 0 } else { n << shift };
                assert_eq!(shl.run(&[v, count]), Ok(modulo(expected, ty)), "{ty:?} {v}");
                let expected = if shift == 0 { n } else { n >> shift };
                assert_eq!(shr.run(&[v, count]), Ok(modulo(expected, ty)), "{ty:?} {v}");

                // Turned to the left by `turn`: what leaves at the top comes in at the bottom.
                let left = |turn: i128| (n << turn) % size + (n >> (bits - turn));
                let turn = i128::from(count.max(0)) % bits;
                assert_eq!(rol.run(&[v, count]), Ok(modulo(left(turn), ty)), "{ty:?}");
                let turn = (bits - turn) % bits;
                assert_eq!(ror.run(&[v, count]), Ok(modulo(left(turn), ty)), "{ty:?}");
            }
        }
    }

    let mut rng = Rng(3);
    let mut and = ints(2, Op::AndI);
    let mut or = ints(2, Op::OrI);
    let mut xor = ints(2, Op::XorI);
    for _ in 0..200 {
        let (a, b) = (rng.next() as i64, rng.next() as i64);
        // Without the operators under test: bit by bit.
        let each = |f: fn(bool, bool) -> bool| {
            let bit = |v: i64, n: i32| (v >> n) & 1 == 1;
            (0..64).fold(0, |sum, n| sum | flag(f(bit(a, n), bit(b, n))) << n)
        };
        assert_eq!(and.run(&[a, b]), Ok(each(|a, b| a && b)));
        assert_eq!(or.run(&[a, b]), Ok(each(|a, b| a || b)));
        assert_eq!(xor.run(&[a, b]), Ok(each(|a, b| a != b)));
    }
}

#[test]
fn single_bits() {
    let mut rng = Rng(4);
    for bit in 0..64 {
        let mut get = Runner::new(&[MemType::I64], Op::BitGet { bit }, MemType::Bool);
        let inputs = [MemType::Bool, MemType::I64];
        let mut set = Runner::new(&inputs, Op::BitSet { bit }, MemType::I64);
        for v in [0, -1, rng.next() as i64] {
            let is_on = v >> bit & 1 == 1;
            assert_eq!(get.run(&[v]), Ok(flag(is_on)), "{v:#x} {bit}");
            for on in [false, true] {
                let expected = if on == is_on { v } else { v ^ 1 << bit };
                assert_eq!(set.run(&[flag(on), v]), Ok(expected), "{v:#x} {bit}");
            }
        }
    }
}

#[test]
fn booleans() {
    let bools = [MemType::Bool; 2];
    for (op, expected) in [
        (Op::AndB, [0, 0, 0, 1]),
        (Op::OrB, [0, 1, 1, 1]),
        (Op::XorB, [0, 1, 1, 0]),
    ] {
        let mut runner = Runner::new(&bools, op, MemType::Bool);
        for (row, expected) in (0..).zip(expected) {
            assert_eq!(runner.run(&[row >> 1, row & 1]), Ok(expected), "{op} {row}");
        }
        // Every byte except 0 is TRUE, as it can come from outside.
        assert_eq!(runner.run(&[0x82, 0x40]), Ok(expected[3]), "{op}");
    }
    let mut not = Runner::new(&bools[..1], Op::NotB, MemType::Bool);
    assert_eq!([0, 1, 0x80].map(|v| not.run(&[v])), [Ok(1), Ok(0), Ok(0)]);

    let mut to_int = Runner::new(&bools[..1], Op::BToI, MemType::I64);
    assert_eq!([0, 1, 2].map(|v| to_int.run(&[v])), [Ok(0), Ok(1), Ok(1)]);
    let mut to_bool = Runner::new(&[MemType::I64], Op::IToB, MemType::Bool);
    for (v, expected) in [(0, 0), (1, 1), (2, 1), (-1, 1), (256, 1), (i64::MIN, 1)] {
        assert_eq!(to_bool.run(&[v]), Ok(expected), "{v}");
    }
}

#[test]
fn choosing_with_sel_and_mux() {
    use MemType::{Bool, I64};
    let mut sel = Runner::new(&[Bool, I64, I64], Op::Select, I64);
    assert_eq!(sel.run(&[0, 10, 20]), Ok(10));
    assert_eq!(sel.run(&[1, 10, 20]), Ok(20));

    for inputs in 1..=16 {
        let mut mux = ints(usize::from(inputs) + 1, Op::Mux { inputs });
        for k in [i64::MIN, -1, 0, 1, 2, 14, 15, 16, i64::MAX] {
            let mut operands = vec![k];
            operands.extend((0..inputs).map(|n| 100 + i64::from(n)));
            let expected = 100 + k.clamp(0, i64::from(inputs) - 1);
            assert_eq!(mux.run(&operands), Ok(expected), "{inputs} {k}");
        }
    }
}

#[test]
fn loops_test_and_step_without_wrapping() {
    let steps = [
        i64::MIN,
        i64::MIN + 1,
        -256,
        -100,
        -2,
        -1,
        0,
        1,
        2,
        3,
        100,
        255,
        65_536,
        i64::MAX,
    ];
    for &ty in IntType::ALL {
        let mut test = Runner::new(&[MemType::I64; 3], Op::LoopTest { ty }, MemType::Bool);
        // LOOP_NEXT leaves two values: store the upper one, and after DROP the lower one.
        let next = |keep: bool| {
            let mut b = Builder::new();
            let vars = [0; 4].map(|_| b.var(&[0; 8]));
            b.ops(vars[..3].iter().map(|at| load(MemType::I64, *at)));
            b.op(Op::LoopNext { ty });
            if keep {
                b.op(store(MemType::I64, vars[3])).op(Op::Drop);
            } else {
                b.op(Op::Drop).op(store(MemType::Bool, vars[3]));
            }
            b.op(Op::Ret);
            let program = b.build();
            verify(&program).unwrap();
            Runner {
                machine: Machine::new(Arc::new(program)),
                operands: vars[..3].to_vec(),
                result: vars[3],
            }
        };
        let (mut value, mut goes_on) = (next(true), next(false));
        let (low, high) = limits(ty);
        for i in edges(ty) {
            for limit in edges(ty).into_iter().step_by(2) {
                for step in steps {
                    let passes = |i: i128| match step {
                        1.. => i <= number(limit, ty),
                        _ => i >= number(limit, ty),
                    };
                    let from = number(i, ty);
                    let expected = if step == 0 {
                        Err(VmError::LoopStepIsZero)
                    } else {
                        Ok(flag(passes(from)))
                    };
                    let row = [i, limit, step];
                    assert_eq!(test.run(&row), expected, "{ty:?} {row:?}");
                    if step == 0 {
                        // LOOP_TEST has stopped the program before this.
                        assert_eq!(goes_on.run(&row), Ok(0), "{ty:?} {row:?}");
                        continue;
                    }
                    let sum = from + i128::from(step);
                    let fits = (low..=high).contains(&sum);
                    let new = if fits { sum as i64 } else { i };
                    assert_eq!(value.run(&row), Ok(new), "{ty:?} {row:?}");
                    let again = flag(fits && passes(sum));
                    assert_eq!(goes_on.run(&row), Ok(again), "{ty:?} {row:?}");
                }
            }
        }
    }
}

/// The results in chapters 5, 6 and 9 of `docs/language.md`.
#[test]
fn results_in_the_language() {
    use IntType::*;
    let wrap = |v, ty| ints(1, Op::Wrap { ty }).run(&[v]);
    assert_eq!(wrap(70000, I16), Ok(4464));
    assert_eq!(wrap(40000, I16), Ok(-25536));
    assert_eq!(wrap(-1, U16), Ok(65535));
    assert_eq!(wrap(-1, U32), Ok(0xFFFF_FFFF));
    assert_eq!(wrap(0x80, I8), Ok(-128));
    assert_eq!(wrap(0x80, I16), Ok(128));

    let two = |op, a, b| ints(2, op).run(&[a, b]);
    assert_eq!(two(Op::Mul { ty: I16 }, 200, 200), Ok(-25536));
    assert_eq!(two(Op::Mul { ty: I32 }, 200, 200), Ok(40000));
    assert_eq!(two(Op::Add { ty: I16 }, 32767, 1), Ok(-32768));
    assert_eq!(two(Op::Sub { ty: U8 }, 0, 1), Ok(255));
    assert_eq!(two(Op::Div { ty: I32 }, -7, 2), Ok(-3));
    assert_eq!(two(Op::Mod { ty: I32 }, -7, 3), Ok(-1));
    assert_eq!(two(Op::Mod { ty: I32 }, 7, -3), Ok(1));
    assert_eq!(two(Op::Div { ty: I16 }, -32768, -1), Ok(-32768));
    assert_eq!(two(Op::Mod { ty: I16 }, -32768, -1), Ok(0));
    assert_eq!(ints(1, Op::Neg { ty: I16 }).run(&[-32768]), Ok(-32768));
    assert_eq!(ints(1, Op::Abs { ty: I16 }).run(&[-32768]), Ok(-32768));

    assert_eq!(two(Op::AndI, 0xF0, 0x3C), Ok(0x30));
    assert_eq!(ints(1, Op::NotI { ty: U8 }).run(&[0x0F]), Ok(0xF0));
    assert_eq!(two(Op::Shl { ty: U8 }, 0x81, 1), Ok(0x02));
    assert_eq!(two(Op::Shr { ty: U8 }, 0x81, 1), Ok(0x40));
    assert_eq!(two(Op::Rol { ty: U8 }, 0x81, 1), Ok(0x03));
    assert_eq!(two(Op::Rol { ty: U8 }, 0x81, 9), Ok(0x03));
    assert_eq!(two(Op::Ror { ty: U8 }, 0x81, 1), Ok(0xC0));

    let mut bit = Runner::new(&[MemType::I64], Op::BitGet { bit: 3 }, MemType::Bool);
    assert_eq!(bit.run(&[0x0008]), Ok(1));
}
