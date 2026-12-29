//! Memory, jumps, calls and the scan.

use std::sync::Arc;

use allocation_counter::measure;
use plc_vm::memory::{MAX_CALLS, OUTPUTS_START};
use plc_vm::{verify, Cmp, IntType, IoBytes, Machine, MemType, Op, Program, VmError, VmFault};

use crate::builder::{call, call_fb, load, store, Builder};
use crate::Rng;

const BOOL: MemType = MemType::Bool;
const INT: MemType = MemType::I16;
const DINT: MemType = MemType::I32;
const LINT: MemType = MemType::I64;

fn start(program: Program) -> Machine {
    if let Err(e) = verify(&program) {
        panic!("{e}\n{program}");
    }
    Machine::new(Arc::new(program))
}

fn scan(machine: &mut Machine) -> Result<(), VmFault> {
    machine.scan(1_000_000, &mut IoBytes::default())
}

fn bytes<const N: usize>(machine: &Machine, at: u32) -> [u8; N] {
    machine.data()[at as usize..][..N].try_into().unwrap()
}

fn dint(machine: &Machine, at: u32) -> i32 {
    i32::from_le_bytes(bytes(machine, at))
}

fn set_dint(machine: &mut Machine, at: u32, value: i32) {
    assert!(machine.write(at, &value.to_le_bytes()));
}

fn push(value: i32) -> Op {
    Op::PushI { value }
}

/// `var := var * 10 + digit` for a DINT. So the digits of `var` tell what ran, in order.
fn note(var: u32, digit: i32) -> [Op; 6] {
    let ty = IntType::I32;
    let [times, plus] = [Op::Mul { ty }, Op::Add { ty }];
    [
        load(DINT, var),
        push(10),
        times,
        push(digit),
        plus,
        store(DINT, var),
    ]
}

#[test]
fn every_type_goes_through_the_memory() {
    let mut rng = Rng(1);
    for &ty in MemType::ALL {
        let mut b = Builder::new();
        // In the block: its first 8 bytes to the 8 bytes after them.
        b.op(Op::LoadThis { ty, offset: 0 });
        b.op(Op::StoreThis { ty, offset: 8 });
        b.op(Op::AddrThis { offset: 0 }).op(Op::LoadAt { ty });
        b.op(Op::AddrThis { offset: 8 })
            .op(Op::Offset { offset: 8 });
        b.op(Op::StoreAt { ty }).op(Op::Ret);
        let function = b.function("Block", 24);

        let source = b.var(&[0; 8]);
        let direct = b.var(&[0xAA; 8]);
        let behind = b.var(&[0xAA; 8]);
        let instance = b.var(&[0xAA; 24]);
        b.op(load(ty, source)).op(store(ty, direct));
        b.op(Op::Addr { at: source }).op(Op::LoadAt { ty });
        b.op(Op::Addr { at: behind }).op(Op::StoreAt { ty });
        b.op(load(ty, source)).op(store(ty, instance));
        b.op(Op::Addr { at: instance }).op(call_fb(function));
        b.op(Op::Ret);
        let mut machine = start(b.build());

        for _ in 0..50 {
            let mut value = [0; 8];
            rng.fill(&mut value);
            assert!(machine.write(source, &value));
            scan(&mut machine).unwrap();
            // Exactly the bytes of the type, and none beside them.
            let mut expected = [0xAA; 8];
            let size = ty.size() as usize;
            expected[..size].copy_from_slice(&value[..size]);
            if ty == BOOL {
                expected[0] = u8::from(value[0] != 0);
            }
            for at in [direct, behind, instance, instance + 8, instance + 16] {
                assert_eq!(bytes(&machine, at), expected, "{ty:?} at {at}");
            }
        }
    }
}

#[test]
fn a_value_is_extended_from_its_own_type() {
    for (ty, expected) in [
        (BOOL, 1),
        (MemType::I8, -2),
        (MemType::U8, 0xFE),
        (INT, -2),
        (MemType::U16, 0xFFFE),
        (DINT, -2),
        (MemType::U32, 0xFFFF_FFFE),
        (LINT, -2),
    ] {
        let mut b = Builder::new();
        let value = b.var(&(-2i64).to_le_bytes());
        let result = b.var(&[0; 8]);
        b.op(load(ty, value));
        if ty == BOOL {
            b.op(Op::BToI);
        }
        b.op(store(LINT, result)).op(Op::Ret);
        let mut machine = start(b.build());
        scan(&mut machine).unwrap();
        assert_eq!(
            i64::from_le_bytes(bytes(&machine, result)),
            expected,
            "{ty:?}"
        );
    }
}

#[test]
fn copy_and_zero() {
    let mut b = Builder::new();
    let a = b.var(&[1, 2, 3, 4, 5, 6, 7, 8]);
    let c = b.var(&[9; 8]);
    b.op(Op::Addr { at: a }).op(Op::Addr { at: c + 1 });
    b.op(Op::Copy { len: 6 });
    // Both ways over itself.
    b.op(Op::Addr { at: a }).op(Op::Addr { at: a + 2 });
    b.op(Op::Copy { len: 5 });
    b.op(Op::Addr { at: c + 2 }).op(Op::Addr { at: c });
    b.op(Op::Copy { len: 4 });
    b.op(Op::Addr { at: a + 7 }).op(Op::Zero { len: 1 });
    b.op(Op::Ret);
    let mut machine = start(b.build());
    scan(&mut machine).unwrap();
    assert_eq!(bytes(&machine, a), [1, 2, 1, 2, 3, 4, 5, 0]);
    assert_eq!(bytes(&machine, c), [2, 3, 4, 5, 4, 5, 6, 9]);
}

/// `r := m[i, j]` for `m : ARRAY[-1..1, 5..8] OF DINT`.
#[test]
fn an_index_is_checked_in_each_dimension() {
    let mut b = Builder::new();
    let values: Vec<u8> = (100i32..112).flat_map(i32::to_le_bytes).collect();
    let m = b.var(&values);
    let [i, j] = [0; 2].map(|_| b.var(&[0; 8]));
    let r = b.var(&[0; 4]);
    let [rows, columns] = [b.index(-1, 3, 16), b.index(5, 4, 4)];
    b.op(Op::Addr { at: m });
    b.op(load(LINT, i)).op(rows);
    b.op(load(LINT, j)).op(columns);
    b.op(Op::LoadAt { ty: DINT }).op(store(DINT, r)).op(Op::Ret);
    let mut machine = start(b.build());

    let mut read = |x: i64, y: i64| {
        assert!(machine.write(i, &x.to_le_bytes()) && machine.write(j, &y.to_le_bytes()));
        scan(&mut machine).map(|()| dint(&machine, r))
    };
    for x in -1..=1 {
        for y in 5..=8 {
            assert_eq!(read(x, y), Ok(100 + (x as i32 + 1) * 4 + y as i32 - 5));
        }
    }
    let fault = |pc, value| {
        Err(VmFault {
            error: VmError::IndexOutOfBounds,
            pc,
            this: 0,
            value,
            task: 0,
        })
    };
    for x in [-2, 2, i64::MIN, i64::MAX, i64::MAX - 1, 1 << 32] {
        assert_eq!(read(x, 5), fault(2, x));
    }
    for y in [4, 9, -1, i64::MIN, i64::MAX, (1 << 32) + 5] {
        assert_eq!(read(0, y), fault(4, y));
    }
}

/// `Swap(a[i], c)` with two references, and a change of `i` in between.
#[test]
fn references_keep_their_address() {
    let mut b = Builder::new();
    let [x, y] = [b.reference(4), b.reference(4)];
    let i = b.var(&2i32.to_le_bytes());
    let a = b.var(&[10i32, 20, 30].map(i32::to_le_bytes).concat());
    let c = b.var(&99i32.to_le_bytes());
    let ty = DINT;
    b.op(push(1)).op(store(DINT, i));
    b.op(Op::RefGet { slot: x }).op(Op::LoadAt { ty });
    b.op(Op::RefGet { slot: y }).op(Op::LoadAt { ty });
    b.op(Op::RefGet { slot: x }).op(Op::StoreAt { ty });
    b.op(Op::RefGet { slot: y }).op(Op::StoreAt { ty });
    b.op(Op::Ret);
    let function = b.function_with("Swap", 0, 0, 2);
    let element = b.index(1, 3, 4);
    b.op(Op::Addr { at: a }).op(load(DINT, i)).op(element);
    b.op(Op::RefArg { slot: x });
    b.op(Op::Addr { at: c }).op(Op::RefArg { slot: y });
    b.op(call(function)).op(Op::Ret);
    let mut machine = start(b.build());
    scan(&mut machine).unwrap();
    let values = [0, 4, 8].map(|offset| dint(&machine, a + offset));
    assert_eq!((values, dint(&machine, c)), ([10, 99, 30], 20));
}

/// `Inner` fills its frame, while `Outer` and the PROGRAM have values in theirs. Its parameter
/// is in the frame of the caller before the call, and its result is there after it.
#[test]
fn each_open_call_has_its_own_frame() {
    let ty = DINT;
    let at = |offset| Op::LoadFrame { ty, offset };
    let to = |offset| Op::StoreFrame { ty, offset };
    let plus = Op::Add { ty: IntType::I32 };
    let mut b = Builder::new();
    // Result at 4, parameter at 0: 10 times the parameter. The rest of the frame becomes 7.
    b.op(at(0)).op(push(10)).op(Op::Mul { ty: IntType::I32 });
    b.op(to(4));
    b.ops((2..16).flat_map(|n| [push(7), to(4 * n)]));
    b.op(Op::Ret);
    let inner = b.function_with("Inner", 0, 64, 0);
    // Inner(x) + x, with a call at two places of the frame.
    b.op(at(0)).op(to(8));
    b.op(at(0)).op(to(16));
    b.op(Op::Call {
        function: inner,
        by: 16,
    });
    b.op(at(20)).op(at(8)).op(plus).op(to(4));
    b.op(push(5)).op(to(40));
    b.op(Op::Call {
        function: inner,
        by: 40,
    });
    b.op(at(4)).op(at(44)).op(plus).op(to(4));
    b.op(Op::Ret);
    let outer = b.function_with("Outer", 0, 48, 0);

    let [sum, first] = [0; 2].map(|_| b.var(&[0; 4]));
    b.op(push(1)).op(to(0));
    b.op(push(3)).op(to(8));
    b.op(Op::Call {
        function: outer,
        by: 8,
    });
    b.op(at(12)).op(store(DINT, sum));
    b.op(at(0)).op(store(DINT, first)).op(Op::Ret);
    let mut program = b.build_with(16);
    // The PROGRAM, `Outer` 8 bytes further, and `Inner` 40 bytes after that.
    program.tasks[0].frames = 8 + 40 + 64;
    program.memory_len = program.frames + program.tasks[0].frames;
    let mut machine = start(program);
    for _ in 0..2 {
        scan(&mut machine).unwrap();
        assert_eq!((dint(&machine, sum), dint(&machine, first)), (83, 1));
    }
}

/// `Long` reads its hidden reference before it sets it. `Short` had the same place in the list
/// for something with less memory behind it.
#[test]
fn a_hidden_reference_starts_at_address_0() {
    let mut b = Builder::new();
    let last = b.var(&[1; 16]) + 15;
    let found = b.var(&[1; 8]);
    let slot = b.reference(1);
    b.op(Op::Addr { at: last }).op(Op::RefSet { slot });
    b.op(Op::Ret);
    let short = b.function("Short", 0);
    let slot = b.reference(8);
    b.op(Op::RefGet { slot }).op(Op::LoadAt { ty: LINT });
    b.op(store(LINT, found)).op(Op::Ret);
    let long = b.function("Long", 0);
    b.op(call(short)).op(call(long)).op(Op::Ret);
    let mut machine = start(b.build());
    let mut io = IoBytes::default();
    io.inputs[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    machine.scan(0, &mut io).unwrap();
    assert_eq!(bytes(&machine, found), [1, 2, 3, 4, 5, 6, 7, 8]);
}

/// The references of a function are still there after a call that had its own.
#[test]
fn each_open_call_has_its_own_references() {
    let mut b = Builder::new();
    let ty = DINT;
    let give = |slot| Op::RefArg { slot };
    let x = b.reference(4);
    b.op(push(5))
        .op(Op::RefGet { slot: x })
        .op(Op::StoreAt { ty });
    b.op(Op::Ret);
    let set = b.function_with("Set", 0, 0, 1);
    // Set(a), Set(hidden), and then a := a + 1.
    let (a, hidden) = (b.reference(4), b.reference(4));
    let other = b.var(&[0; 4]);
    b.op(Op::Addr { at: other }).op(Op::RefSet { slot: hidden });
    for slot in [a, hidden] {
        b.op(Op::RefGet { slot }).op(give(0)).op(call(set));
    }
    b.op(Op::RefGet { slot: a }).op(Op::LoadAt { ty });
    b.op(push(1)).op(Op::Add { ty: IntType::I32 });
    b.op(Op::RefGet { slot: a })
        .op(Op::StoreAt { ty })
        .op(Op::Ret);
    let middle = b.function_with("Middle", 0, 0, 1);
    // Something in the frame of the PROGRAM.
    let result = b.var(&[0; 4]);
    b.op(Op::AddrFrame { offset: 60 })
        .op(give(0))
        .op(call(middle));
    b.op(Op::LoadFrame { ty, offset: 60 })
        .op(store(DINT, result));
    b.op(Op::Ret);
    let mut machine = start(b.build());
    scan(&mut machine).unwrap();
    assert_eq!((dint(&machine, result), dint(&machine, other)), (6, 5));
}

#[test]
fn and_or_jump_over_their_right_side() {
    for (is_and, left, expected, ran) in [
        (true, false, 0, 0),
        (true, true, 1, 1),
        (false, false, 1, 1),
        (false, true, 1, 0),
    ] {
        let mut b = Builder::new();
        let [result, count] = [0; 2].map(|_| b.var(&[0; 4]));
        let to = b.label();
        b.op(Op::PushB { value: left });
        b.op(if is_and {
            Op::AndJump { to }
        } else {
            Op::OrJump { to }
        });
        // The right side is TRUE and leaves a mark.
        b.ops(note(count, 1)).op(Op::PushB { value: true });
        b.place(to).op(store(BOOL, result)).op(Op::Ret);
        let mut machine = start(b.build());
        scan(&mut machine).unwrap();
        let found = (dint(&machine, result), dint(&machine, count));
        assert_eq!(found, (expected, ran), "{is_and} {left}");
    }
}

#[test]
fn case_goes_to_the_range_with_the_value() {
    let targets = |unsigned: bool, ranges: &[(i64, i64)], values: &[(i64, i32)]| {
        let mut b = Builder::new();
        let [value, result] = [0; 2].map(|_| b.var(&[0; 8]));
        let labels: Vec<_> = ranges.iter().map(|_| b.label()).collect();
        let [other, end] = [0; 2].map(|_| b.label());
        let with_labels = ranges.iter().zip(&labels);
        let ranges: Vec<_> = with_labels.map(|((lo, hi), to)| (*lo, *hi, *to)).collect();
        let case = b.case(unsigned, &ranges, other);
        b.op(load(LINT, value)).op(case);
        for (number, label) in (1..).zip(labels) {
            b.place(label).op(push(number)).op(store(DINT, result));
            b.op(Op::Jump { to: end });
        }
        b.place(other).op(push(0)).op(store(DINT, result));
        b.place(end).op(Op::Ret);
        let mut machine = start(b.build());
        for (v, expected) in values {
            assert!(machine.write(value, &v.to_le_bytes()));
            scan(&mut machine).unwrap();
            assert_eq!(dint(&machine, result), *expected, "{ranges:?} {v}");
        }
    };
    let (min, max) = (i64::MIN, i64::MAX);
    targets(false, &[], &[(0, 0), (min, 0), (max, 0)]);
    targets(
        false,
        &[(min, -10), (-1, -1), (0, 0), (5, 7), (max, max)],
        &[
            (min, 1),
            (-10, 1),
            (-9, 0),
            (-2, 0),
            (-1, 2),
            (0, 3),
            (1, 0),
            (4, 0),
            (5, 4),
            (6, 4),
            (7, 4),
            (8, 0),
            (max - 1, 0),
            (max, 5),
        ],
    );
    // For ULINT, -1 is the highest number.
    targets(
        true,
        &[(0, 3), (max, min), (-5, -1)],
        &[
            (0, 1),
            (3, 1),
            (4, 0),
            (max, 2),
            (min, 2),
            (min + 1, 0),
            (-6, 0),
            (-5, 3),
            (-1, 3),
        ],
    );
}

/// `FOR var := start TO limit BY step`, as in the design. Gives the passes and the value of the
/// variable afterwards.
fn for_loop(ty: MemType, int: IntType, range: [i64; 3]) -> Result<(Vec<i64>, i64), VmError> {
    let mut b = Builder::new();
    let [var, limit, step, count] = [0; 4].map(|_| b.var(&[0; 8]));
    let passes = b.var(&[0; 8 * 300]);
    let [body, end] = [0; 2].map(|_| b.label());
    for value in range {
        let number = b.number(value as u64);
        b.op(Op::PushI64 { number });
    }
    b.ops([store(LINT, step), store(LINT, limit), store(ty, var)]);
    let operands = [load(ty, var), load(LINT, limit), load(LINT, step)];
    b.ops(operands).op(Op::LoopTest { ty: int });
    b.op(Op::JumpF { to: end });
    // passes[count] := var; count := count + 1;
    let element = b.index(0, 300, 8);
    b.place(body).op(load(ty, var));
    b.op(Op::Addr { at: passes })
        .op(load(DINT, count))
        .op(element);
    b.op(Op::StoreAt { ty: LINT });
    b.ops([
        load(DINT, count),
        push(1),
        Op::Add { ty: IntType::I32 },
        store(DINT, count),
    ]);
    b.ops(operands).op(Op::LoopNext { ty: int });
    b.op(store(ty, var)).op(Op::JumpT { to: body });
    b.place(end)
        .op(load(ty, var))
        .op(store(LINT, var))
        .op(Op::Ret);

    let mut machine = start(b.build());
    scan(&mut machine).map_err(|fault| fault.error)?;
    let lint = |at| i64::from_le_bytes(bytes(&machine, at));
    let passes = (0..dint(&machine, count) as u32).map(|n| lint(passes + 8 * n));
    Ok((passes.collect(), lint(var)))
}

#[test]
fn for_loops() {
    let int = |range| for_loop(INT, IntType::I16, range);
    assert_eq!(int([1, 3, 1]), Ok((vec![1, 2, 3], 4)));
    assert_eq!(int([1, 10, 4]), Ok((vec![1, 5, 9], 13)));
    assert_eq!(int([3, 1, 1]), Ok((vec![], 3)));
    let usint = for_loop(MemType::U8, IntType::U8, [0, 255, 1]);
    assert_eq!(usint, Ok(((0..=255).collect(), 255)));
    let uint = for_loop(MemType::U16, IntType::U16, [2, 0, -1]);
    assert_eq!(uint, Ok((vec![2, 1, 0], 0)));
    // At both ends of 64 bits.
    let high = i64::MAX;
    let lint = for_loop(LINT, IntType::I64, [high - 5, high, 3]);
    assert_eq!(lint, Ok((vec![high - 5, high - 2], high - 2)));
    let ulint = for_loop(LINT, IntType::U64, [-3, -1, 1]);
    assert_eq!(ulint, Ok((vec![-3, -2, -1], -1)));
    // A step of 0 stops the program, also when no pass would run.
    for range in [[1, 3, 0], [3, 1, 0]] {
        assert_eq!(int(range), Err(VmError::LoopStepIsZero));
    }
}

#[test]
fn division_by_zero_stops_at_that_place() {
    for op in [Op::Div { ty: IntType::I32 }, Op::Mod { ty: IntType::U64 }] {
        let mut b = Builder::new();
        let [before, after, divisor] = [0; 3].map(|_| b.var(&[0; 4]));
        b.op(push(1)).op(store(DINT, before));
        b.op(push(5)).op(load(DINT, divisor)).op(op);
        b.op(store(DINT, after)).op(Op::Ret);
        let mut machine = start(b.build());
        let fault = VmFault {
            error: VmError::DivisionByZero,
            pc: 4,
            this: 0,
            value: 0,
            task: 0,
        };
        assert_eq!(scan(&mut machine), Err(fault));
        assert_eq!((dint(&machine, before), dint(&machine, after)), (1, 0));
        // The next scan begins at the first instruction, with the variables as they are.
        set_dint(&mut machine, before, 9);
        set_dint(&mut machine, divisor, 2);
        assert_eq!(scan(&mut machine), Ok(()));
        assert_eq!(dint(&machine, before), 1);
    }
}

/// `Inner` in `Outer` in the PROGRAM. Each has its own memory, and a function has no instance.
#[test]
fn blocks_work_on_their_own_instance() {
    let mut b = Builder::new();
    let ty = DINT;
    let mark = b.var(&[0; 4]);
    b.ops(note(mark, 1)).op(Op::Ret);
    let function = b.function("Fun", 0);

    // Counts, and calls the function in between.
    b.op(Op::LoadThis { ty, offset: 0 }).op(call(function));
    b.op(push(1)).op(Op::Add { ty: IntType::I32 });
    b.op(Op::StoreThis { ty, offset: 0 }).op(Op::Ret);
    let inner = b.function("Inner", 4);

    b.op(Op::AddrThis { offset: 4 }).op(call_fb(inner));
    b.op(Op::AddrThis { offset: 8 }).op(call_fb(inner));
    b.op(Op::AddrThis { offset: 8 }).op(call_fb(inner));
    b.op(push(7))
        .op(Op::StoreThis { ty, offset: 0 })
        .op(Op::Ret);
    let outer = b.function("Outer", 12);

    let instances = b.var(&[0; 24]);
    for at in [instances, instances + 12, instances + 12] {
        b.op(Op::Addr { at }).op(call_fb(outer));
    }
    b.op(Op::Ret);
    let mut machine = start(b.build());
    scan(&mut machine).unwrap();
    let values = [0, 4, 8, 12, 16, 20].map(|offset| dint(&machine, instances + offset));
    assert_eq!(values, [7, 1, 2, 7, 2, 4]);
    assert_eq!(dint(&machine, mark), 111_111_111);
}

#[test]
fn a_fault_tells_the_instance() {
    let mut b = Builder::new();
    b.op(push(1)).op(push(0)).op(Op::Div { ty: IntType::I32 });
    b.op(Op::Drop).op(Op::Ret);
    let function = b.function("Fun", 0);
    // Fails itself when its first byte is TRUE, and otherwise in the function.
    let to = b.label();
    b.op(Op::LoadThis {
        ty: BOOL,
        offset: 0,
    })
    .op(Op::JumpF { to });
    b.op(push(1))
        .op(push(0))
        .op(Op::Mod { ty: IntType::I32 })
        .op(Op::Drop);
    b.place(to).op(call(function)).op(Op::Ret);
    let block = b.function("Block", 1);
    let instance = b.var(&[1]);
    b.op(Op::Addr { at: instance }).op(call_fb(block));
    b.op(Op::Ret);
    let mut machine = start(b.build());
    let place = |fault: VmFault| (fault.error, fault.pc, fault.this);
    let error = VmError::DivisionByZero;
    let fault = scan(&mut machine).map_err(place);
    assert_eq!(fault, Err((error, 9, instance)));
    assert!(machine.write(instance, &[0]));
    assert_eq!(scan(&mut machine).map_err(place), Err((error, 2, 0)));
}

/// 32 POUs, each with 63 values on the stack when it calls the next one.
#[test]
fn the_deepest_calls_with_the_fullest_stack() {
    let mut b = Builder::new();
    let sum = b.var(&[0; 4]);
    for depth in 1..=MAX_CALLS as i32 {
        b.ops((0..63).map(|n| push(depth * n)));
        if depth > 1 {
            let function = depth as u16 - 2;
            b.op(call(function));
        }
        b.op(push(1));
        b.ops((0..63).map(|_| Op::Add { ty: IntType::I32 }));
        b.op(load(DINT, sum)).op(Op::Add { ty: IntType::I32 });
        b.op(store(DINT, sum)).op(Op::Ret);
        if depth < MAX_CALLS as i32 {
            b.function(&format!("F{depth}"), 0);
        }
    }
    let mut machine = start(b.build());
    scan(&mut machine).unwrap();
    let expected: i32 = (1..=32).map(|depth| depth * (0..63).sum::<i32>() + 1).sum();
    assert_eq!(dint(&machine, sum), expected);
}

#[test]
fn an_endless_loop_ends_with_the_step_limit() {
    let mut b = Builder::new();
    let count = b.var(&[0; 4]);
    let to = b.here();
    let ty = IntType::I32;
    b.ops([
        load(DINT, count),
        push(1),
        Op::Add { ty },
        store(DINT, count),
    ]);
    b.op(Op::Jump { to });
    let mut program = b.build();
    program.steps_per_scan = 1_000;
    let mut machine = start(program);
    for passes in [200, 400] {
        let fault = scan(&mut machine).unwrap_err();
        assert_eq!((fault.error, fault.pc), (VmError::TooManySteps, 0));
        assert_eq!(dint(&machine, count), passes);
    }

    // Exactly enough, and one less.
    for (limit, error) in [(5, None), (4, Some(VmError::TooManySteps))] {
        let mut b = Builder::new();
        b.ops([Op::Now, Op::Drop, Op::Now, Op::Drop, Op::Ret]);
        let mut program = b.build();
        program.steps_per_scan = limit;
        let result = scan(&mut start(program));
        assert_eq!(result.err().map(|fault| fault.error), error, "{limit}");
    }
}

#[test]
fn the_program_time_starts_with_the_second_scan() {
    let mut b = Builder::new();
    let times = b.var(&[0; 16]);
    b.op(Op::Now).op(store(LINT, times));
    b.op(Op::Now).op(store(LINT, times + 8)).op(Op::Ret);
    let mut machine = start(b.build());
    let mut now = 0;
    for (dt, sum) in [(5, 0), (10, 10), (0, 10), (7, 17)] {
        machine.scan(dt, &mut IoBytes::default()).unwrap();
        now = i64::from_le_bytes(bytes(&machine, times));
        assert_eq!(now, sum);
        assert_eq!(i64::from_le_bytes(bytes(&machine, times + 8)), sum);
        assert_eq!(machine.now_ns(), sum);
    }
    machine.set_now_ns(i64::MAX - 1);
    machine.scan(now as u64, &mut IoBytes::default()).unwrap();
    assert_eq!(machine.now_ns(), i64::MAX);
}

/// `%QB1 := %IB3; %QX2.7 := TRUE;`, and then perhaps a division by zero.
#[test]
fn inputs_come_in_and_outputs_go_out() {
    let mut b = Builder::new();
    let divisor = b.var(&1i32.to_le_bytes());
    let byte = MemType::U8;
    b.op(load(byte, 3)).op(store(byte, OUTPUTS_START + 1));
    b.op(Op::PushB { value: true })
        .op(load(byte, OUTPUTS_START + 2));
    b.op(Op::BitSet { bit: 7 })
        .op(store(byte, OUTPUTS_START + 2));
    b.op(push(1))
        .op(load(DINT, divisor))
        .op(Op::Div { ty: IntType::I32 });
    b.op(Op::Drop).op(Op::Ret);
    let mut program = b.build();
    program.written = [0; 80];
    program.written[1] = 0xFF;
    program.written[2] = 0x81;
    program.tasks[0].written = program.written;
    let mut machine = start(program);

    let mut io = IoBytes::default();
    io.inputs[3] = 0x5A;
    // From the scan before. The program writes only two bits of byte 2, and nothing of byte 0.
    io.outputs[..4].copy_from_slice(&[0xFF, 0x11, 0x13, 0xFF]);
    machine.scan(0, &mut io).unwrap();
    assert_eq!(io.outputs[..4], [0, 0x5A, 0x81, 0]);
    assert_eq!(io.inputs[3], 0x5A);
    assert_eq!(machine.data()[3], 0x5A);

    // An unfinished faulted run does not send its outputs (R-16.4.2, R-16.6.2).
    io = IoBytes::default();
    set_dint(&mut machine, divisor, 0);
    io.inputs[3] = 0x77;
    let fault = machine.scan(0, &mut io).unwrap_err();
    assert_eq!(fault.error, VmError::DivisionByZero);
    assert_eq!(io.outputs[..4], [0, 0, 0, 0]);
}

#[test]
fn the_text_of_a_program() {
    let mut b = Builder::new();
    b.op(Op::LoadThis {
        ty: BOOL,
        offset: 1,
    })
    .op(Op::Drop)
    .op(Op::Ret);
    let block = b.function("Motor", 24);
    b.op(Op::Ret);
    b.reference(8);
    let function = b.function_with("Empty", 0, 0, 1);
    let slot = b.reference(4);
    let m = b.var(&[0; 96]);
    let [first, other] = [0; 2].map(|_| b.label());
    let element = b.index(1, 4, 24);
    let numbers = [(-5i64) as u64, 0.1f64.to_bits()].map(|bits| b.number(bits));
    let case = b.case(false, &[(-1, 3, first)], other);
    b.op(Op::Addr { at: m }).op(push(2)).op(element);
    b.op(call_fb(block)).op(Op::AddrFrame { offset: 8 });
    b.op(Op::RefArg { slot: 0 }).op(call(function));
    b.op(Op::Addr { at: m }).op(Op::RefSet { slot });
    b.op(Op::PushF {
        bits: 1.5f32.to_bits(),
    })
    .op(Op::Drop);
    b.op(Op::PushD { number: numbers[1] }).op(Op::Drop);
    b.op(Op::CmpI {
        cmp: Cmp::Le,
        unsigned: true,
    });
    b.op(Op::PushI64 { number: numbers[0] }).op(case);
    b.place(first)
        .op(Op::Ret)
        .place(other)
        .op(Op::Jump { to: first });
    let expected = "\
memory 4384, variables up to 288, frames from 288, scan 1000 us, 100000 steps, slice 100000
task Main: every 1, programs [Main], frame of 4096 bytes, 2 refs

Motor: block 0, 24 bytes, frame of 64 bytes
    0  LOAD_THIS BOOL 1
    1  DROP
    2  RET

Empty: function 1, frame of 0 bytes, 1 VAR_IN_OUT
    3  RET

Main: program, frame of 64 bytes
    4  ADDR 192
    5  PUSH_I 2
    6  INDEX 0 ; 1..4, 24 bytes
    7  CALL_FB 0 64 ; Motor
    8  ADDR_FRAME 8
    9  REF_ARG 0
   10  CALL 1 64 ; Empty
   11  ADDR 192
   12  REF_SET 0 ; 4 bytes
   13  PUSH_F 1069547520 ; 1.5
   14  DROP
   15  PUSH_D 1 ; 0.1
   16  DROP
   17  CMP_I LE TRUE
   18  PUSH_I64 0 ; -5
   19  CASE 0 ; -1..3 to 20, other to 21
   20  RET
   21  JUMP 20
";
    assert_eq!(b.build().to_string(), expected);
}

#[test]
fn a_scan_does_not_allocate() {
    let control = measure(|| drop(std::hint::black_box(vec![1u8; 100])));
    assert_eq!(control.count_total, 1, "the counter must work");

    let mut b = Builder::new();
    let values = b.var(&[0; 400]);
    let i = b.var(&1i32.to_le_bytes());
    b.op(Op::Ret);
    let function = b.function("Empty", 0);
    let element = b.index(1, 100, 4);
    b.op(call(function)).op(load(DINT, i));
    b.op(Op::Addr { at: values }).op(load(DINT, i)).op(element);
    b.op(Op::StoreAt { ty: DINT });
    b.op(Op::Addr { at: values })
        .op(Op::Addr { at: values + 200 });
    b.op(Op::Copy { len: 200 }).op(Op::Ret);
    let mut machine = start(b.build());
    for (index, ok) in [(1, true), (100, true), (101, false)] {
        set_dint(&mut machine, i, index);
        let work = measure(|| assert_eq!(scan(&mut machine).is_ok(), ok));
        assert_eq!(work.count_total, 0);
    }
}
