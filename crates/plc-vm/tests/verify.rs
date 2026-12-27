//! What `verify` refuses, and that everything it accepts runs.

mod common;

use std::collections::HashSet;
use std::mem::discriminant;

use common::{program, Io, Rng, OP_KINDS};
use plc_vm::{Op, VmError, VmFault, VmProgram, MAX_STEPS_PER_SCAN, MAX_VM_OPS, MAX_VM_STACK};

#[track_caller]
fn refuses(ops: &[Op], error: VmError, pc: u16) {
    assert_eq!(program(ops).verify(), Err(VmFault { error, pc }), "{ops:?}");
}

#[test]
fn empty_program_and_running_past_the_end_are_fine() {
    assert_eq!(VmProgram::empty().verify(), Ok(()));
    assert_eq!(program(&[Op::PushInt(1)]).verify(), Ok(()));
}

#[test]
fn refuses_jumps_outside_the_program() {
    refuses(&[Op::Jump(1)], VmError::InvalidJumpTarget(1), 0);
    refuses(
        &[Op::PushBool(true), Op::JumpIfFalse(99)],
        VmError::InvalidJumpTarget(99),
        1,
    );
}

#[test]
fn refuses_addresses_outside_the_process_image() {
    for op in [
        Op::LoadDi { byte: 8, bit: 0 },
        Op::LoadDi { byte: 0, bit: 8 },
        Op::LoadDq { byte: 20, bit: 0 },
        Op::StoreDq { byte: 20, bit: 0 },
        Op::StoreDq { byte: 0, bit: 8 },
        Op::LoadAi { ch: 9 },
        Op::LoadAq { ch: 8 },
        Op::StoreAq { ch: 8 },
        Op::LoadEncPos { ch: 7 },
    ] {
        refuses(&[op], VmError::InvalidAddress, 0);
        // Also where no path leads.
        refuses(&[Op::Halt, op], VmError::InvalidAddress, 1);
    }
}

#[test]
fn refuses_variables_and_blocks_that_do_not_exist() {
    for op in [
        Op::LoadBool(64),
        Op::StoreBool(64),
        Op::LoadInt(64),
        Op::StoreInt(64),
        Op::LoadReal(32),
        Op::StoreReal(32),
        Op::CallTon { id: 16, pt_ms: 1 },
        Op::CallTof { id: 8, pt_ms: 1 },
        Op::CallRTrig { id: 16 },
        Op::CallFTrig { id: 8 },
        pid(4, 1.0, 0.0, 100.0),
    ] {
        refuses(&[op], VmError::InvalidIndex, 0);
    }
}

fn pid(id: u8, kp: f32, out_min: f32, out_max: f32) -> Op {
    Op::CallPid {
        id,
        kp,
        ki: 0.0,
        kd: 0.0,
        out_min,
        out_max,
    }
}

#[test]
fn refuses_pid_parameters_that_would_panic_or_give_nonsense() {
    for op in [
        pid(0, 1.0, 1.0, 0.0),
        pid(0, 1.0, f32::NAN, 100.0),
        pid(0, 1.0, 0.0, f32::NAN),
        pid(0, 1.0, 0.0, f32::INFINITY),
        pid(0, f32::NAN, 0.0, 100.0),
    ] {
        refuses(&[op], VmError::InvalidParameter, 0);
    }
}

#[test]
fn refuses_wrong_types_and_missing_operands() {
    refuses(&[Op::Not], VmError::StackUnderflow, 0);
    refuses(&[Op::PushInt(1), Op::AddInt], VmError::StackUnderflow, 1);
    refuses(&[Op::PushInt(1), Op::Not], VmError::TypeMismatch, 1);
    refuses(
        &[Op::PushBool(true), Op::PushInt(1), Op::AddInt],
        VmError::TypeMismatch,
        2,
    );
    refuses(
        &[Op::PushInt(1), Op::PushReal(1.0), Op::AddReal],
        VmError::TypeMismatch,
        2,
    );
}

#[test]
fn refuses_too_much_stack() {
    let mut ops = vec![Op::PushInt(1); MAX_VM_STACK];
    assert_eq!(program(&ops).verify(), Ok(()));
    ops.push(Op::PushInt(1));
    refuses(&ops, VmError::StackOverflow, MAX_VM_STACK as u16);
}

#[test]
fn refuses_paths_that_meet_with_a_different_stack() {
    // One path pushes an INT, the other nothing.
    refuses(
        &[
            Op::PushBool(true),
            Op::JumpIfFalse(3),
            Op::PushInt(1),
            Op::Halt,
        ],
        VmError::StackMismatch,
        3,
    );
    // The same depth but another type.
    let ops = [
        Op::PushBool(true),
        Op::JumpIfFalse(4),
        Op::PushInt(1),
        Op::Jump(5),
        Op::PushReal(1.0),
        Op::Halt,
    ];
    assert_eq!(
        program(&ops).verify().map_err(|f| f.error),
        Err(VmError::StackMismatch)
    );
    // A loop that grows the stack.
    refuses(&[Op::PushInt(1), Op::Jump(0)], VmError::StackMismatch, 0);
}

#[test]
fn refuses_a_bad_length_or_step_budget() {
    let mut program = VmProgram::empty();
    program.len = MAX_VM_OPS + 1;
    assert_eq!(
        program.verify().map_err(|f| f.error),
        Err(VmError::ProgramTooLarge)
    );

    let mut program = VmProgram::empty();
    for (steps, ok) in [
        (0, false),
        (1, true),
        (MAX_STEPS_PER_SCAN, true),
        (MAX_STEPS_PER_SCAN + 1, false),
        (u32::MAX, false),
    ] {
        program.max_steps_per_scan = steps;
        assert_eq!(program.verify().is_ok(), ok, "{steps}");
    }
}

#[derive(Default)]
struct Tally {
    accepted: usize,
    finished: usize,
    out_of_steps: usize,
    kinds: HashSet<std::mem::Discriminant<Op>>,
}

impl Tally {
    /// If `verify` accepts the program, runs some scans with random inputs and variables.
    fn check(&mut self, rng: &mut Rng, program: &VmProgram) {
        if program.verify().is_err() {
            return;
        }
        self.accepted += 1;
        self.kinds
            .extend(program.code[..program.len].iter().map(discriminant));
        let mut state = rng.state();
        let mut io = Io::new();
        for _ in 0..4 {
            rng.inputs(&mut io);
            match state.execute(program, rng.period_ns(), &mut io) {
                Ok(()) => self.finished += 1,
                Err(fault) if fault.error == VmError::StepBudgetExceeded => self.out_of_steps += 1,
                Err(fault) => panic!("{fault}: {:?}", &program.code[..program.len]),
            }
        }
    }
}

#[test]
fn a_verified_program_only_fails_on_the_step_budget() {
    let mut rng = Rng(2);

    let mut noise = Tally::default();
    for _ in 0..200_000 {
        let program = rng.noise(8);
        noise.check(&mut rng, &program);
    }
    assert!(noise.accepted > 1_000, "{}", noise.accepted);

    let mut valid = Tally::default();
    let mut mutated = Tally::default();
    for _ in 0..10_000 {
        let mut program = rng.valid_program();
        assert_eq!(
            program.verify(),
            Ok(()),
            "{:?}",
            &program.code[..program.len]
        );
        valid.check(&mut rng, &program);
        for _ in 0..3 {
            let at = rng.below(program.len);
            program.code[at] = rng.op(program.len, true);
            mutated.check(&mut rng, &program);
        }
    }
    assert_eq!(valid.kinds.len(), OP_KINDS);
    assert!(valid.finished > 1_000, "{}", valid.finished);
    assert!(valid.out_of_steps > 100, "{}", valid.out_of_steps);
    assert!(mutated.accepted > 1_000, "{}", mutated.accepted);
    assert!(mutated.accepted < 29_000, "{}", mutated.accepted);
}
