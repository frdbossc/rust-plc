//! What the instructions do.

mod common;

use common::{program, Io};
use plc_vm::{Op, Value, VarType, VmError, VmFault, VmState};

const MS: u64 = 1_000_000;

/// Runs one scan and returns `%QW0`.
fn int_result(ops: &[Op]) -> i32 {
    let mut ops = ops.to_vec();
    ops.push(Op::StoreAq { ch: 0 });
    let program = program(&ops);
    program.verify().unwrap();
    let mut io = Io::new();
    VmState::new().execute(&program, MS, &mut io).unwrap();
    io.aq[0]
}

/// Runs one scan and returns `%QX0.0`.
fn bool_result(ops: &[Op]) -> bool {
    let mut ops = ops.to_vec();
    ops.push(Op::StoreDq { byte: 0, bit: 0 });
    let program = program(&ops);
    program.verify().unwrap();
    let mut io = Io::new();
    VmState::new().execute(&program, MS, &mut io).unwrap();
    io.dq.get(0, 0)
}

#[test]
fn int_arithmetic_saturates() {
    let calc = |a, b, op| int_result(&[Op::PushInt(a), Op::PushInt(b), op]);
    assert_eq!(calc(i32::MIN, -1, Op::DivInt), i32::MAX);
    assert_eq!(calc(i32::MAX, 1, Op::AddInt), i32::MAX);
    assert_eq!(calc(i32::MIN, 1, Op::SubInt), i32::MIN);
    assert_eq!(calc(i32::MIN, -1, Op::MulInt), i32::MAX);
    assert_eq!(calc(i32::MAX, i32::MIN, Op::MulInt), i32::MIN);
    assert_eq!(int_result(&[Op::PushInt(i32::MIN), Op::NegInt]), i32::MAX);
}

#[test]
fn int_division_drops_the_fraction_and_by_zero_gives_zero() {
    let div = |a, b| int_result(&[Op::PushInt(a), Op::PushInt(b), Op::DivInt]);
    assert_eq!(div(7, 2), 3);
    assert_eq!(div(-7, 2), -3);
    assert_eq!(div(5, 0), 0);
    assert_eq!(div(i32::MIN, 0), 0);
}

#[test]
fn real_division_by_zero_gives_zero() {
    let div = |b| {
        int_result(&[
            Op::PushReal(9.0),
            Op::PushReal(b),
            Op::DivReal,
            Op::RealToInt,
        ])
    };
    assert_eq!(div(3.0), 3);
    assert_eq!(div(0.0), 0);
    assert_eq!(div(-0.0), 0);
}

#[test]
fn compare_int_and_real() {
    let table = [
        (Op::EqInt, Op::EqReal, [false, true, false]),
        (Op::NeInt, Op::NeReal, [true, false, true]),
        (Op::LtInt, Op::LtReal, [true, false, false]),
        (Op::LeInt, Op::LeReal, [true, true, false]),
        (Op::GtInt, Op::GtReal, [false, false, true]),
        (Op::GeInt, Op::GeReal, [false, true, true]),
    ];
    for (int, real, expected) in table {
        for (a, expected) in [4, 5, 6].into_iter().zip(expected) {
            assert_eq!(
                bool_result(&[Op::PushInt(a), Op::PushInt(5), int]),
                expected,
                "{a} {int:?} 5"
            );
            assert_eq!(
                bool_result(&[Op::PushReal(f64::from(a)), Op::PushReal(5.0), real]),
                expected,
                "{a} {real:?} 5"
            );
        }
        for (a, b) in [(f64::NAN, 5.0), (5.0, f64::NAN), (f64::NAN, f64::NAN)] {
            assert_eq!(
                bool_result(&[Op::PushReal(a), Op::PushReal(b), real]),
                real == Op::NeReal,
                "{a} {real:?} {b}"
            );
        }
    }
}

#[test]
fn an_endless_loop_stops_on_the_step_budget() {
    let program = program(&[Op::PushBool(true), Op::StoreBool(3), Op::Jump(0)]);
    program.verify().unwrap();
    let mut state = VmState::new();
    assert_eq!(
        state.execute(&program, MS, &mut Io::new()),
        Err(VmFault {
            error: VmError::StepBudgetExceeded,
            pc: 500 % 3
        })
    );
    assert_eq!(state.read(VarType::Bool, 3), Some(Value::Bool(true)));
}

#[test]
fn a_program_may_use_its_whole_budget() {
    let mut program = program(&[Op::PushInt(1), Op::StoreInt(0)]);
    program.max_steps_per_scan = 2;
    assert_eq!(VmState::new().execute(&program, MS, &mut Io::new()), Ok(()));
    program.max_steps_per_scan = 1;
    assert_eq!(
        VmState::new().execute(&program, MS, &mut Io::new()),
        Err(VmFault {
            error: VmError::StepBudgetExceeded,
            pc: 1
        })
    );
}

#[test]
fn an_unverified_program_gives_an_error_and_never_panics() {
    let mut rng = common::Rng(1);
    let mut errors = 0;
    for _ in 0..50_000 {
        let mut program = rng.noise(12);
        if rng.chance(5) {
            program.len = usize::MAX;
        }
        let mut state = rng.state();
        let mut io = Io::new();
        rng.inputs(&mut io);
        errors += usize::from(state.execute(&program, MS, &mut io).is_err());
    }
    assert!(errors > 1_000, "{errors}");
}

#[test]
fn variables_are_read_and_written_with_their_own_type() {
    let mut state = VmState::new();
    assert_eq!(state.write(VarType::Real, 31, Value::Real(1.5)), Ok(()));
    assert_eq!(state.read(VarType::Real, 31), Some(Value::Real(1.5)));
    assert_eq!(state.vars().reals[31], 1.5);
    assert_eq!(state.vars().read(VarType::Real, 31), Some(Value::Real(1.5)));

    assert_eq!(state.read(VarType::Real, 32), None);
    assert_eq!(
        state.write(VarType::Real, 32, Value::Real(1.5)),
        Err(VmError::InvalidIndex)
    );
    for (ty, value) in [
        (VarType::Bool, Value::Int(1)),
        (VarType::Int, Value::Real(1.0)),
        (VarType::Real, Value::Int(1)),
    ] {
        assert_eq!(state.write(ty, 0, value), Err(VmError::TypeMismatch));
    }
}
