//! Programs that the verifier must refuse, at least one for each reason, and those next to them
//! that it must accept.

use std::collections::HashSet;

use plc_vm::memory::{
    MAX_MEMORY_LEN, MAX_OPS, MAX_PROGRAMS, MAX_SCAN_US, MAX_STEPS_PER_SCAN, MAX_TABLE, MAX_TASKS,
    MAX_TASK_EVERY, MIN_SCAN_US, OUTPUT_BYTES,
};
use plc_vm::op::{Give, Need, Reach, Slot, Take, OPS};
use plc_vm::verify::Reason;
use plc_vm::{
    verify, BlockInfo, CaseRange, CaseTable, Family, Function, IndexTable, IntType, MemType, Op,
    Program, TaskInfo, VerifyError, NO_FUNCTION,
};

use crate::builder::{call, call_fb, load, store, Builder, FRAMES, WINDOW};

/// The first instruction of the code under test, in `block` and in `main`.
const START: u32 = 2;
/// Bytes of an instance of the block `Tested`.
const THIS: u32 = 64;

fn function(name: &str, start: u32, end: u32, this_size: u32) -> Function {
    Function {
        name: name.to_string(),
        start,
        end,
        this_size,
        window: WINDOW,
        in_outs: 0,
        refs: Box::new([8, 1]),
    }
}

/// `Fun` is function 0, `Block` with 16 bytes is function 1. There are two entries in each
/// table: arrays of 4 * 8 and 3 * 5 bytes. Each function has references of 8 bytes and 1 byte.
fn program(tested: &[Op], in_block: bool) -> Program {
    let mut builder = Builder::new();
    builder.var(&[0; 2_000]);
    builder.op(Op::Ret);
    let mut program = builder.build();
    let end = START + tested.len() as u32;
    let mut code = vec![Op::Ret; START as usize];
    code.extend_from_slice(tested);
    let mut functions = vec![function("Fun", 0, 1, 0), function("Block", 1, 2, 16)];
    if in_block {
        code.push(Op::Ret);
        functions.push(function("Tested", START, end, THIS));
        functions.push(function("Main", end, end + 1, 0));
    } else {
        functions.push(function("Main", START, end, 0));
    }
    let index = |low, count, stride| IndexTable { low, count, stride };
    let case = |other| CaseTable {
        unsigned: false,
        ranges: Box::new([]),
        other,
    };
    program.marks = vec![0; code.len().div_ceil(8)].into();
    program.code = code.into();
    let main_idx = functions.len() as u16 - 1;
    program.functions = functions.into();
    program.tasks[0].programs = Box::new([main_idx]);
    // Those of two functions.
    program.tasks[0].refs = 4;
    program.numbers = Box::new([1, 2]);
    program.indexes = Box::new([index(1, 4, 8), index(-1, 3, 5)]);
    program.cases = Box::new([case(START + 2), case(START + 4)]);
    program.blocks = Box::new([
        BlockInfo {
            size: 16,
            is: Box::new([0]),
            at: Box::default(),
        },
        BlockInfo {
            size: 24,
            is: Box::new([0, 1]),
            at: Box::default(),
        },
    ]);
    program.families = Box::new([
        Family {
            in_outs: Box::new([]),
            first: 0,
            functions: Box::new([1, 1]),
        },
        Family {
            in_outs: Box::new([]),
            first: 0,
            functions: Box::new([1, 1]),
        },
    ]);
    program
}

fn main(tested: &[Op]) -> Result<(), VerifyError> {
    verify(&program(tested, false))
}

fn block(tested: &[Op]) -> Result<(), VerifyError> {
    verify(&program(tested, true))
}

/// `at` counts from the start of the code under test.
fn refused(at: u32, reason: Reason) -> Result<(), VerifyError> {
    Err(VerifyError {
        pc: Some(START + at),
        reason,
    })
}

const B: Op = Op::PushB { value: true };
const I: Op = Op::PushI { value: 1 };
const F: Op = Op::PushF { bits: 0 };
const D: Op = Op::PushD { number: 0 };
const RET: Op = Op::Ret;
const DROP: Op = Op::Drop;

/// An address with exactly `len` bytes behind it (within `[0..frames)`, valid in all POUs).
fn address(len: u32) -> Op {
    let frames = program(&[RET], false).frames;
    Op::Addr { at: frames - len }
}

/// The columns "Stack" of the table in `docs/design/language.md`, for the operands of
/// [`example`]. `A8` needs 8 bytes, `x` is any value.
const EFFECTS: &[(&str, &str)] = &[
    ("RET", ">"),
    ("JUMP", ">"),
    ("JUMP_F", "B>"),
    ("JUMP_T", "B>"),
    ("AND_JUMP", "B>"),
    ("OR_JUMP", "B>"),
    ("CASE", "I>"),
    ("CALL", ">"),
    ("CALL_FB", "Ainstance>"),
    ("CALL_V", "A1>"),
    ("PUSH_B", ">B"),
    ("PUSH_I", ">I"),
    ("PUSH_I64", ">I"),
    ("PUSH_F", ">F"),
    ("PUSH_D", ">D"),
    ("ADDR", ">memory-1"),
    ("ADDR_THIS", ">this-1"),
    ("OFFSET", "A2>rest-1"),
    ("INDEX", "Aarray I>element"),
    ("REF_GET", ">ref"),
    ("REF_SET", "Aref>"),
    ("DROP", "x>"),
    ("ADDR_FRAME", ">frame-1"),
    ("REF_ARG", "A1>"),
    ("AS_BLOCK", "Ablock>same"),
    ("TO_REF", "A1>I"),
    ("LOAD", ">I"),
    ("LOAD_THIS", ">I"),
    ("LOAD_AT", "A1>I"),
    ("STORE", "I>"),
    ("STORE_THIS", "I>"),
    ("STORE_AT", "I A1>"),
    ("COPY", "A1 A1>"),
    ("ZERO", "A1>"),
    ("LOAD_FRAME", ">I"),
    ("STORE_FRAME", "I>"),
    ("DEREF", "I>bytes-1"),
    ("CAST", "I>I"),
    ("ADD", "I I>I"),
    ("SUB", "I I>I"),
    ("MUL", "I I>I"),
    ("DIV", "I I>I"),
    ("MOD", "I I>I"),
    ("NEG", "I>I"),
    ("ABS", "I>I"),
    ("WRAP", "I>I"),
    ("CMP_I", "I I>B"),
    ("MIN_I", "I I>I"),
    ("MAX_I", "I I>I"),
    ("LIMIT_I", "I I I>I"),
    ("NOT_B", "B>B"),
    ("AND_B", "B B>B"),
    ("OR_B", "B B>B"),
    ("XOR_B", "B B>B"),
    ("NOT_I", "I>I"),
    ("AND_I", "I I>I"),
    ("OR_I", "I I>I"),
    ("XOR_I", "I I>I"),
    ("SHL", "I I>I"),
    ("SHR", "I I>I"),
    ("ROL", "I I>I"),
    ("ROR", "I I>I"),
    ("BIT_GET", "I>B"),
    ("BIT_SET", "B I>I"),
    ("MATH1_F", "F>F"),
    ("MATH1_D", "D>D"),
    ("MATH2_F", "F F>F"),
    ("MATH2_D", "D D>D"),
    ("MATH3_F", "F F F>F"),
    ("MATH3_D", "D D D>D"),
    ("CMP_F", "F F>B"),
    ("CMP_D", "D D>B"),
    ("I_TO_F", "I>F"),
    ("I_TO_D", "I>D"),
    ("F_TO_D", "F>D"),
    ("D_TO_F", "D>F"),
    ("F_TO_I", "F>I"),
    ("D_TO_I", "D>I"),
    ("F_TRUNC", "F>I"),
    ("D_TRUNC", "D>I"),
    ("B_TO_I", "B>I"),
    ("I_TO_B", "I>B"),
    ("SELECT", "B x x>x"),
    ("MUX", "I x x x>x"),
    ("LOOP_TEST", "I I I>B"),
    ("LOOP_NEXT", "I I I>B I"),
    ("STR_COPY", "A4 A3>"),
    ("STR_CMP", "A3 A4>B"),
    ("STR_LEN", "A3>I"),
    ("STR_FIND", "A3 A4>I"),
    ("STR_LEFT", "A4 I A3>"),
    ("STR_RIGHT", "A4 I A3>"),
    ("STR_MID", "A4 I I A3>"),
    ("STR_CONCAT", "A4 A5 A3>"),
    ("STR_INSERT", "A4 A5 I A3>"),
    ("STR_DELETE", "A4 I I A3>"),
    ("STR_REPLACE", "A4 A5 I I A3>"),
    ("I_TO_STR", "I A3>"),
    ("B_TO_STR", "B A3>"),
    ("F_TO_STR", "F A3>"),
    ("D_TO_STR", "D A3>"),
    ("STR_TO_I", "A3>I"),
    ("STR_TO_B", "A3>B"),
    ("STR_TO_F", "A3>F"),
    ("STR_TO_D", "A3>D"),
    ("BLOCK", "A32>"),
    ("NOW", ">I"),
    ("ALARM", "A32>"),
];

/// The instruction with this code and 5 bytes of operands, or 6 for a call. Entries of tables, places and types have number 1, and maximum
/// lengths of strings are 2, 3 and 4 in the order of the file. `MUX` has 3 inputs.
fn example(code: u8, next: u32) -> Op {
    let to = next.to_le_bytes();
    let operands: [u8; 5] = match code {
        0x01..=0x05 => [to[0], to[1], to[2], to[3], 0],
        0x06 | 0x07 | 0x1D => [0; 5],
        0x2A => [1, 0, 1, 0, 0],
        0x71 => [3, 0, 0, 0, 0],
        0x81 => [0, 2, 3, 0, 0],
        0x80..=0x8A => [2, 3, 4, 0, 0],
        0x8B..=0x92 => [2, 0, 0, 0, 0],
        _ => [1, 0, 0, 0, 0],
    };
    let bytes = [&[code], &operands[..], &[0]].concat();
    Op::decode(&mut bytes.as_slice()).unwrap()
}

#[test]
fn the_effect_of_every_instruction() {
    let slot = |slot| ["B", "I", "F", "D"][slot as usize];
    let take = |take: &Take| match *take {
        Take::Is(s) => slot(s).to_string(),
        Take::Any => "x".to_string(),
        Take::Address(Need::Bytes(bytes)) => format!("A{bytes}"),
        Take::Address(Need::MoreThan(bytes)) => format!("A{}", bytes + 1),
        Take::Address(Need::Array(_)) => "Aarray".to_string(),
        Take::Address(Need::Ref(_)) => "Aref".to_string(),
        Take::Address(Need::Instance(_)) => "Ainstance".to_string(),
        Take::Address(Need::Block(_)) => "Ablock".to_string(),
    };
    let give = |give: &Give| match *give {
        Give::Is(s) => slot(s).to_string(),
        Give::Any => "x".to_string(),
        Give::Address(Reach::Memory(at)) => format!("memory-{at}"),
        Give::Address(Reach::This(offset)) => format!("this-{offset}"),
        Give::Address(Reach::Frame(offset)) => format!("frame-{offset}"),
        Give::Address(Reach::Rest(offset)) => format!("rest-{offset}"),
        Give::Address(Reach::Element(_)) => "element".to_string(),
        Give::Address(Reach::Ref(_)) => "ref".to_string(),
        Give::Address(Reach::Same) => "same".to_string(),
        Give::Address(Reach::Bytes(len)) => format!("bytes-{len}"),
    };
    assert_eq!(EFFECTS.len(), OPS.len());
    for (info, (name, expected)) in OPS.iter().zip(EFFECTS) {
        let effect = example(info.code, 0).effect();
        let takes: Vec<_> = effect.takes().iter().map(take).collect();
        let gives: Vec<_> = effect.gives().iter().map(give).collect();
        let found = format!("{}>{}", takes.join(" "), gives.join(" "));
        assert_eq!((info.name, found.as_str()), (*name, *expected));
    }

    // The types in memory.
    for (ty, value) in [
        (MemType::Bool, Slot::B),
        (MemType::I8, Slot::I),
        (MemType::I64, Slot::I),
        (MemType::F32, Slot::F),
        (MemType::F64, Slot::D),
    ] {
        assert_eq!(load(ty, 0).effect().gives(), [Give::Is(value)]);
        assert_eq!(store(ty, 0).effect().takes(), [Take::Is(value)]);
    }
}

/// Every instruction with the right operands, and with each one of another type or too short.
#[test]
fn every_instruction_needs_its_operands() {
    let error_at = |ops: &[Op]| {
        let error = block(ops).unwrap_err();
        (error.pc.unwrap() - START, error.reason)
    };
    let mut refusals = 0;
    for info in OPS {
        let takes = example(info.code, 0).effect();
        let takes = takes.takes();
        let count = takes.len() as u32;
        // It goes to the instruction after it. There the rest of the stack is wrong at the latest,
        // so an error at the instruction itself is about its operands.
        let op = example(info.code, START + count + 1);
        let right: Vec<_> = takes
            .iter()
            .map(|take| match *take {
                Take::Is(Slot::B) => B,
                Take::Is(Slot::I) | Take::Any => I,
                Take::Is(Slot::F) => F,
                Take::Is(Slot::D) => D,
                Take::Address(need) => address(needed(need)),
            })
            .collect();
        let with = |operands: &[Op]| [operands, &[op, B, B, RET]].concat();
        let (at, reason) = error_at(&with(&right));
        assert!(at > count, "{op}: {reason}");

        for place in 0..takes.len() {
            let mut wrong = vec![(address(200), Reason::WrongType)];
            wrong.extend([B, I, F, D].map(|value| (value, Reason::WrongType)));
            match takes[place] {
                Take::Address(need) => {
                    wrong[0] = match needed(need) {
                        1 => continue,
                        len => (address(len - 1), Reason::TooShort),
                    }
                }
                // One alone can have each type.
                Take::Any if takes.len() == 1 => wrong.truncate(1),
                _ => wrong.retain(|(op, _)| *op != right[place]),
            }
            for (value, reason) in wrong {
                let mut operands = right.clone();
                operands[place] = value;
                let found = error_at(&with(&operands));
                assert_eq!(found, (count, reason), "{op}: {value} at {place}");
                refusals += 1;
            }
        }
        if count > 0 {
            let found = error_at(&with(&right[1..]));
            assert_eq!(found, (count - 1, Reason::StackEmpty), "{op}");
        }
    }
    assert!(refusals > 500, "{refusals}");
}

/// What the entries with number 1 of [`program`] need.
fn needed(need: Need) -> u32 {
    match need {
        Need::Bytes(bytes) => bytes,
        Need::MoreThan(bytes) => bytes + 1,
        Need::Array(_) => 15,
        Need::Ref(_) => 1,
        Need::Instance(_) => 16,
        Need::Block(_) => 24,
    }
}

#[test]
fn all_values_of_select_and_mux_have_one_type() {
    for value in [B, I, F, D] {
        assert_eq!(main(&[B, value, value, Op::Select, DROP, RET]), Ok(()));
        let mux = Op::Mux { inputs: 2 };
        assert_eq!(main(&[I, value, value, mux, DROP, RET]), Ok(()));
        for other in [B, I, F, D] {
            if other != value {
                let mixed = [B, value, other, Op::Select, DROP, RET];
                assert_eq!(main(&mixed), refused(3, Reason::WrongType));
            }
        }
    }
    // The result has that type.
    let sum = Op::Add { ty: IntType::I32 };
    assert_eq!(main(&[I, B, I, I, Op::Select, sum, DROP, RET]), Ok(()));
    let ops = [I, B, F, F, Op::Select, sum, DROP, RET];
    assert_eq!(main(&ops), refused(5, Reason::WrongType));
    let two = address(4);
    let ops = [B, two, two, Op::Select, DROP, RET];
    assert_eq!(main(&ops), refused(3, Reason::WrongType));
}

#[test]
fn operands_and_entries() {
    let zero = |len| [address(200), Op::Zero { len }, RET];
    assert_eq!(main(&zero(1)), Ok(()));
    assert_eq!(main(&zero(0)), refused(1, Reason::Operand));
    let bit = |bit| [I, Op::BitGet { bit }, DROP, RET];
    assert_eq!(main(&bit(63)), Ok(()));
    assert_eq!(main(&bit(64)), refused(1, Reason::Operand));
    let mux = [I, Op::Mux { inputs: 0 }, RET];
    assert_eq!(main(&mux), refused(1, Reason::Operand));

    let array = address(200);
    for (last, next) in [
        (
            vec![Op::PushI64 { number: 1 }, DROP, RET],
            vec![Op::PushI64 { number: 2 }, DROP, RET],
        ),
        (
            vec![Op::PushD { number: 1 }, DROP, RET],
            vec![Op::PushD { number: 2 }, DROP, RET],
        ),
        (
            vec![array, I, Op::Index { table: 1 }, Op::Zero { len: 1 }, RET],
            vec![array, I, Op::Index { table: 2 }, Op::Zero { len: 1 }, RET],
        ),
        (
            vec![Op::RefGet { slot: 1 }, Op::Zero { len: 1 }, RET],
            vec![Op::RefGet { slot: 2 }, Op::Zero { len: 1 }, RET],
        ),
        (
            vec![array, Op::RefSet { slot: 1 }, RET],
            vec![array, Op::RefSet { slot: 2 }, RET],
        ),
        (
            vec![I, Op::Case { table: 0 }, RET],
            vec![I, Op::Case { table: 2 }, RET],
        ),
        (
            vec![array, Op::AsBlock { block: 1 }, Op::Zero { len: 1 }, RET],
            vec![array, Op::AsBlock { block: 2 }, Op::Zero { len: 1 }, RET],
        ),
        (
            vec![array, Op::CallV { family: 1, by: 0 }, RET],
            vec![array, Op::CallV { family: 2, by: 0 }, RET],
        ),
    ] {
        assert_eq!(main(&last), Ok(()));
        let error = main(&next).unwrap_err();
        assert_eq!(error.reason, Reason::NoEntry, "{next:?}");
    }
}

#[test]
fn addresses_stay_in_the_memory_and_the_instance() {
    let memory = program(&[RET], false).memory_len;
    for &ty in MemType::ALL {
        let last = memory - ty.size();
        let value = [B, I, F, D][ty.slot() as usize];
        assert_eq!(main(&[load(ty, last), DROP, RET]), Ok(()));
        assert_eq!(main(&[value, store(ty, last), RET]), Ok(()));
        // Also where the sum doesn't fit in 32 bits.
        for at in [last + 1, memory, u32::MAX] {
            let outside = Reason::OutsideMemory;
            assert_eq!(main(&[load(ty, at), DROP, RET]), refused(0, outside));
            assert_eq!(main(&[value, store(ty, at), RET]), refused(1, outside));
        }

        let last = THIS - ty.size();
        let ops = |offset| {
            let [load, store] = [Op::LoadThis { ty, offset }, Op::StoreThis { ty, offset }];
            [load, store, RET]
        };
        assert_eq!(block(&ops(last)), Ok(()));
        for offset in [last + 1, THIS, u32::MAX] {
            let outside = Reason::OutsideInstance;
            assert_eq!(block(&ops(offset)), refused(0, outside));
            let ops = [value, ops(offset)[1], RET];
            assert_eq!(block(&ops), refused(1, outside));
        }
        // The PROGRAM has no instance.
        assert_eq!(main(&ops(0)), refused(0, Reason::OutsideInstance));

        let last = WINDOW - ty.size();
        let ops = |offset| {
            let [load, store] = [Op::LoadFrame { ty, offset }, Op::StoreFrame { ty, offset }];
            [load, store, RET]
        };
        assert_eq!(main(&ops(last)), Ok(()));
        assert_eq!(block(&ops(last)), Ok(()));
        for offset in [last + 1, WINDOW, u32::MAX] {
            let outside = Reason::OutsideFrame;
            assert_eq!(main(&ops(offset)), refused(0, outside));
            assert_eq!(main(&[value, ops(offset)[1], RET]), refused(1, outside));
        }
    }

    let zero = Op::Zero { len: 1 };
    assert_eq!(main(&[Op::Addr { at: memory - 1 }, zero, RET]), Ok(()));
    let ops = [Op::Addr { at: memory }, zero, RET];
    assert_eq!(main(&ops), refused(0, Reason::OutsideMemory));
    let this = |offset| [Op::AddrThis { offset }, zero, RET];
    assert_eq!(block(&this(THIS - 1)), Ok(()));
    assert_eq!(block(&this(THIS)), refused(0, Reason::OutsideInstance));
    assert_eq!(main(&this(0)), refused(0, Reason::OutsideInstance));
    let frame = |offset| [Op::AddrFrame { offset }, zero, RET];
    assert_eq!(main(&frame(WINDOW - 1)), Ok(()));
    assert_eq!(main(&frame(WINDOW)), refused(0, Reason::OutsideFrame));
}

/// How many bytes are behind an address, after each way to make one.
#[test]
fn the_memory_behind_an_address() {
    let element = [address(200), I, Op::Index { table: 0 }];
    for (make, in_block, len) in [
        (vec![address(20)], false, 20),
        (vec![Op::AddrThis { offset: 4 }], true, THIS - 4),
        (vec![Op::AddrFrame { offset: 4 }], true, WINDOW - 4),
        (vec![address(20), Op::Offset { offset: 19 }], false, 1),
        (vec![address(20), Op::Offset { offset: 0 }], false, 20),
        // The last of 4 elements of 8 bytes.
        (element.to_vec(), false, 200 - 24),
        (vec![address(32), I, Op::Index { table: 0 }], false, 8),
        (vec![Op::RefGet { slot: 0 }], false, 8),
        (vec![address(20), Op::AsBlock { block: 0 }], false, 20),
        (vec![I, Op::Deref { kind: 9, len: 12 }], false, 12),
    ] {
        for (len, ok) in [(len, true), (len + 1, false)] {
            let ops = [&make[..], &[Op::Zero { len }, RET]].concat();
            let expected = if ok {
                Ok(())
            } else {
                refused(make.len() as u32, Reason::TooShort)
            };
            assert_eq!(verify(&program(&ops, in_block)), expected, "{make:?} {len}");
        }
    }
    let ops = [address(20), Op::Offset { offset: 20 }, DROP, RET];
    assert_eq!(main(&ops), refused(1, Reason::TooShort));
    let ops = [address(20), Op::Offset { offset: u32::MAX }, DROP, RET];
    assert_eq!(main(&ops), refused(1, Reason::TooShort));
    let ops = [address(31), I, Op::Index { table: 0 }, DROP, RET];
    assert_eq!(main(&ops), refused(2, Reason::TooShort));
    let ops = [address(7), Op::RefSet { slot: 0 }, RET];
    assert_eq!(main(&ops), refused(1, Reason::TooShort));
}

#[test]
fn calls() {
    assert_eq!(main(&[call(0), RET]), Ok(()));
    let block_with = |function, len| [address(len), call_fb(function), RET];
    assert_eq!(main(&block_with(1, 16)), Ok(()));
    assert_eq!(main(&block_with(1, 15)), refused(1, Reason::TooShort));
    assert_eq!(main(&block_with(0, 16)), refused(1, Reason::CallKind));
    let ops = [call(1), RET];
    assert_eq!(main(&ops), refused(0, Reason::CallKind));
    // Itself, a later one, and one that doesn't exist.
    for function in [2, 3, u16::MAX] {
        let ops = [address(200), call_fb(function), RET];
        assert_eq!(block(&ops), refused(1, Reason::CallOrder));
        let ops = [call(function), RET];
        assert_eq!(block(&ops), refused(0, Reason::CallOrder));
    }
}

/// `tested` as the PROGRAM, with functions that take references: `Two` one of 8 bytes and one of
/// 1 byte, and the block `One` one of 8 bytes. Both have a hidden one too.
fn with_in_outs(tested: &[Op]) -> Result<(), VerifyError> {
    let mut program = program(tested, false);
    program.families = Box::new([]);
    for (function, in_outs, refs) in [(0, 2, &[8, 1, 99][..]), (1, 1, &[8, 99])] {
        program.functions[function].in_outs = in_outs;
        program.functions[function].refs = refs.into();
    }
    program.tasks[0].refs = 5;
    verify(&program)
}

#[test]
fn a_call_gets_its_references() {
    let give = |slot| Op::RefArg { slot };
    let two = |a, b| [address(a), give(0), address(b), give(1), call(0), RET];
    let one = |a| [address(a), give(0), address(16), call_fb(1), RET];
    assert_eq!(with_in_outs(&two(8, 1)), Ok(()));
    assert_eq!(with_in_outs(&two(99, 99)), Ok(()));
    assert_eq!(with_in_outs(&one(8)), Ok(()));
    assert_eq!(with_in_outs(&two(7, 1)), refused(4, Reason::TooShort));
    assert_eq!(with_in_outs(&two(1, 8)), refused(4, Reason::TooShort));
    assert_eq!(with_in_outs(&one(7)), refused(3, Reason::TooShort));
    // A reference of the caller, and something in its frame.
    let ops = [
        Op::RefGet { slot: 0 },
        give(0),
        Op::AddrFrame { offset: 63 },
        give(1),
        call(0),
        RET,
    ];
    assert_eq!(with_in_outs(&ops), Ok(()));

    // Too few, too many, and in another order.
    let missing = Reason::Given;
    assert_eq!(with_in_outs(&[call(0), RET]), refused(0, missing));
    let ops = [address(8), give(0), call(0), RET];
    assert_eq!(with_in_outs(&ops), refused(2, missing));
    let ops = [
        address(8),
        give(0),
        address(8),
        give(1),
        address(16),
        call_fb(1),
        RET,
    ];
    assert_eq!(with_in_outs(&ops), refused(5, missing));
    let order = Reason::GivenOrder;
    let ops = [address(8), give(1), RET];
    assert_eq!(with_in_outs(&ops), refused(1, order));
    let ops = [address(8), give(0), address(8), give(0), RET];
    assert_eq!(with_in_outs(&ops), refused(3, order));
    let ops = [I, give(0), RET];
    assert_eq!(with_in_outs(&ops), refused(1, Reason::WrongType));

    // Another call in between would write over them.
    let ops = [
        address(8),
        give(0),
        address(8),
        give(1),
        address(16),
        call_fb(1),
        address(1),
        give(1),
        call(0),
        RET,
    ];
    assert_eq!(with_in_outs(&ops), refused(5, missing));
    // Calculations are fine, but what stands below isn't in reach.
    let ops = [
        address(8),
        give(0),
        I,
        DROP,
        address(1),
        give(1),
        call(0),
        RET,
    ];
    assert_eq!(with_in_outs(&ops), Ok(()));
    let ops = [I, address(8), give(0), DROP, RET];
    assert_eq!(with_in_outs(&ops), refused(3, Reason::WrongType));
    let ops = [
        address(8),
        give(0),
        I,
        address(1),
        give(1),
        call(0),
        DROP,
        RET,
    ];
    assert_eq!(with_in_outs(&ops), refused(5, missing));

    // None is left at the end, and no way leads around one.
    let ops = [address(8), give(0), RET];
    assert_eq!(with_in_outs(&ops), refused(2, Reason::StackLeft));
    let to = |target: u32| START + target;
    let ops = [
        B,
        Op::JumpF { to: to(4) },
        address(8),
        give(0),
        address(1),
        give(1),
        call(0),
        RET,
    ];
    assert_eq!(with_in_outs(&ops), refused(4, Reason::StackDiffers));
    let ops = [
        address(8),
        give(0),
        address(1),
        give(1),
        call(0),
        B,
        Op::JumpT { to: to(2) },
        RET,
    ];
    assert_eq!(with_in_outs(&ops), refused(6, Reason::JumpBack));
    // Two ways with the same reference meet.
    let ops = |a, b| {
        [
            B,
            Op::JumpF { to: to(5) },
            address(a),
            give(0),
            Op::Jump { to: to(7) },
            address(b),
            give(0),
            address(1),
            give(1),
            call(0),
            RET,
        ]
    };
    assert_eq!(with_in_outs(&ops(8, 8)), Ok(()));
    assert_eq!(with_in_outs(&ops(8, 9)), refused(7, Reason::StackDiffers));
}

/// They take no place on the real stack.
#[test]
fn a_call_gets_many_references() {
    let with = |count: u16| {
        let mut ops: Vec<_> = (0..count)
            .flat_map(|slot| [address(8), Op::RefArg { slot }])
            .collect();
        ops.extend([call(0), RET]);
        let mut program = program(&ops, false);
        program.functions[0].in_outs = count.into();
        program.functions[0].refs = vec![8; count.into()].into();
        program.tasks[0].refs = u32::from(count) + 2;
        program
    };
    assert_eq!(verify(&with(60_000)), Ok(()));
    let mut short = with(60_000);
    short.tasks[0].refs -= 1;
    assert_eq!(verify(&short).unwrap_err().reason, Reason::RefPlaces);
}

/// `F0` with a frame of 16 bytes, `F1` with 24 bytes that calls it 32 bytes further, and the
/// PROGRAM with 8 bytes that calls `F1` after `by` bytes and then `F0` after 96 bytes.
#[test]
fn the_memory_for_frames() {
    let needs = |by| {
        let mut b = Builder::new();
        b.op(RET);
        b.function_with("F0", 0, 16, 0);
        b.op(Op::Call {
            function: 0,
            by: 32,
        })
        .op(RET);
        b.function_with("F1", 0, 24, 0);
        b.op(Op::Call { function: 1, by });
        b.op(Op::Call {
            function: 0,
            by: 96,
        })
        .op(RET);
        b.build_with(8)
    };
    for (by, needed) in [
        (8u32, 112u32),
        (64, 112),
        (65, 113),
        (72, 120),
        (1_000, 1_048),
    ] {
        let fit = needed.next_multiple_of(8);
        let too_small = if needed % 8 == 0 {
            fit - 8
        } else {
            needed - needed % 8
        };
        for (len, ok) in [(fit, true), (too_small, false)] {
            let mut program = needs(by);
            program.tasks[0].frames = len;
            program.memory_len = program.frames + len;
            let expected = match ok {
                true => Ok(()),
                false => Err(VerifyError {
                    pc: None,
                    reason: Reason::Frames,
                }),
            };
            assert_eq!(verify(&program), expected, "{by} {len}");
        }
    }
    assert_eq!(verify(&needs(u32::MAX)).unwrap_err().reason, Reason::Frames);
}

/// A chain of functions that call each other, with the PROGRAM.
fn chain(depth: u16) -> Program {
    let mut b = Builder::new();
    for number in 0..depth {
        if let Some(function) = number.checked_sub(1) {
            // The other way round for the second call: the deepest one counts.
            b.op(call(function)).op(call(0));
        }
        b.op(RET);
        if number + 1 < depth {
            b.function(&format!("F{number}"), 0);
        }
    }
    b.build()
}

#[test]
fn calls_are_at_most_32_deep() {
    assert_eq!(verify(&chain(32)), Ok(()));
    let error = verify(&chain(33)).unwrap_err();
    assert_eq!(error.reason, Reason::CallDepth);
}

#[test]
fn a_function_uses_at_most_64_places() {
    let with = |count: usize| {
        let mut ops = vec![I; count];
        ops.extend(vec![DROP; count]);
        ops.push(RET);
        main(&ops)
    };
    assert_eq!(with(64), Ok(()));
    assert_eq!(with(65), refused(64, Reason::StackFull));
}

#[test]
fn jumps() {
    let to = |target: u32| START + target;
    let jump = |target| Op::Jump { to: to(target) };
    let if_false = |target| Op::JumpF { to: to(target) };

    // Forward, with the same values on both ways.
    let ops = [I, B, if_false(4), Op::BToI, DROP, RET];
    assert_eq!(main(&ops), refused(3, Reason::WrongType));
    let ops = [I, B, if_false(5), DROP, I, DROP, RET];
    assert_eq!(main(&ops), Ok(()));
    let ops = [I, B, if_false(5), DROP, F, DROP, RET];
    assert_eq!(main(&ops), refused(5, Reason::StackDiffers));
    let ops = [I, B, if_false(4), DROP, RET];
    assert_eq!(main(&ops), refused(4, Reason::StackDiffers));
    // Two jumps to one place.
    let ops = [B, if_false(5), I, B, if_false(5), RET];
    assert_eq!(main(&ops), refused(4, Reason::StackDiffers));
    // Addresses count with their length, also when both are long enough.
    let zero = Op::Zero { len: 1 };
    let ops = |a, b| [B, if_false(4), address(a), jump(5), address(b), zero, RET];
    assert_eq!(main(&ops(9, 9)), Ok(()));
    assert_eq!(main(&ops(9, 8)), refused(5, Reason::StackDiffers));

    // AND_JUMP and OR_JUMP leave the B only for the jump.
    for op in [Op::AndJump { to: to(3) }, Op::OrJump { to: to(3) }] {
        assert_eq!(main(&[B, op, B, DROP, RET]), Ok(()));
        let ops = [B, op, Op::Now, DROP, RET];
        assert_eq!(main(&ops), refused(3, Reason::StackDiffers));
        let ops = [B, op, DROP, B, DROP, RET];
        assert_eq!(main(&ops), refused(2, Reason::StackEmpty));
    }

    // Back, with nothing on the stack at both ends.
    assert_eq!(main(&[B, if_false(0), RET]), Ok(()));
    assert_eq!(main(&[jump(0)]), Ok(()));
    let ops = [I, B, if_false(0), DROP, RET];
    assert_eq!(main(&ops), refused(2, Reason::JumpBack));
    let ops = [I, B, DROP, DROP, B, if_false(2), RET];
    assert_eq!(main(&ops), refused(5, Reason::JumpBack));
    // Also when the values are the same.
    let ops = [I, B, if_false(1), DROP, RET];
    assert_eq!(main(&ops), refused(2, Reason::JumpBack));
    let ops = [B, Op::AndJump { to: to(0) }, RET];
    assert_eq!(main(&ops), refused(1, Reason::JumpBack));
    let ops = [B, Op::OrJump { to: to(1) }, RET];
    assert_eq!(main(&ops), refused(1, Reason::JumpBack));

    // Out of the function: into another one, one after its end, and far away.
    for target in [0, 1, to(2), to(3), u32::MAX] {
        for op in [
            Op::JumpF { to: target },
            Op::JumpT { to: target },
            Op::AndJump { to: target },
            Op::OrJump { to: target },
        ] {
            let found = main(&[B, op]);
            assert_eq!(found, refused(1, Reason::JumpOutside), "{op}");
            assert_eq!(block(&[B, op]), found, "{op}");
        }
    }
    assert_eq!(main(&[jump(1)]), refused(0, Reason::JumpOutside));
}

#[test]
fn every_instruction_is_reached() {
    let to = |target: u32| START + target;
    let not_reached = |at| refused(at, Reason::NotReached);
    assert_eq!(main(&[RET, RET]), not_reached(1));
    assert_eq!(main(&[Op::Jump { to: to(2) }, RET, RET]), not_reached(1));
    assert_eq!(
        main(&[I, Op::Case { table: 1 }, RET, RET, RET]),
        not_reached(2)
    );
    // A jump back doesn't make up for it: that one isn't reached either.
    let ops = [Op::Jump { to: to(3) }, RET, Op::Jump { to: to(1) }, RET];
    assert_eq!(main(&ops), not_reached(1));

    assert_eq!(main(&[I, DROP]), refused(1, Reason::NoEnd));
    assert_eq!(
        block(&[B, Op::JumpT { to: to(0) }]),
        refused(1, Reason::NoEnd)
    );
    assert_eq!(main(&[I, RET]), refused(1, Reason::StackLeft));
}

#[test]
fn case_tables() {
    // I, CASE, then 4 times RET.
    let with = |unsigned, ranges: &[(i64, i64, u32)], other| {
        let mut program = program(&[I, Op::Case { table: 0 }, RET, RET], false);
        let range = |&(low, high, to)| CaseRange {
            low,
            high,
            to: START + to,
        };
        program.cases[0] = CaseTable {
            unsigned,
            ranges: ranges.iter().map(range).collect(),
            other: START + other,
        };
        verify(&program)
    };
    assert_eq!(with(false, &[(-5, 0, 3), (1, 1, 3)], 2), Ok(()));
    assert_eq!(with(true, &[(0, 9, 3), (-5, -1, 3)], 2), Ok(()));
    let unsorted = Err(VerifyError {
        pc: None,
        reason: Reason::CaseTable,
    });
    for (unsigned, ranges) in [
        (false, &[(1, 0, 3)][..]),
        (false, &[(1, 5, 3), (5, 6, 3)]),
        (false, &[(1, 5, 3), (0, 0, 3)]),
        (false, &[(0, 9, 3), (-5, -1, 3)]),
        (false, &[(1, 1, 3), (1, 1, 3)]),
        (true, &[(-1, 0, 3)]),
        (true, &[(-5, -1, 3), (0, 9, 3)]),
    ] {
        assert_eq!(with(unsigned, ranges, 2), unsorted, "{ranges:?}");
    }
    // Only forward, and inside the function.
    for (range, other) in [(1, 2), (0, 2), (3, 1), (3, 0)] {
        let found = with(false, &[(0, 0, range)], other);
        assert_eq!(found, refused(1, Reason::JumpBack));
    }
    assert_eq!(
        with(false, &[(0, 0, 3)], 4),
        refused(1, Reason::JumpOutside)
    );
    assert_eq!(
        with(false, &[(0, 0, 4)], 3),
        refused(1, Reason::JumpOutside)
    );
    // The values below the selector come along.
    let ops = [I, I, Op::Case { table: 0 }, DROP, RET];
    let mut left = program(&ops, false);
    left.cases[0].other = START + 3;
    assert_eq!(verify(&left), Ok(()));

    // Each table belongs to one CASE. Otherwise the work would grow with the number of CASE
    // times the size of the table.
    let case = Op::Case { table: 0 };
    let twice = program(&[I, case, I, case, RET], false);
    assert_eq!(verify(&twice), refused(3, Reason::CaseTwice));
}

#[test]
fn tables() {
    let base = || program(&[RET], false);
    let memory = base().memory_len;
    let frames = base().frames;
    let index = |low, count, stride| {
        move |p: &mut Program| p.indexes[1] = IndexTable { low, count, stride }
    };
    let f =
        |n: usize, change: fn(&mut Function)| move |p: &mut Program| change(&mut p.functions[n]);
    type Change = Box<dyn Fn(&mut Program)>;
    let accepted: Vec<Change> = vec![
        Box::new(|p| p.scan_us = MIN_SCAN_US),
        Box::new(|p| p.scan_us = MAX_SCAN_US),
        Box::new(|p| p.steps_per_scan = 1),
        Box::new(|p| p.steps_per_scan = MAX_STEPS_PER_SCAN),
        Box::new(|p| p.steps_per_slice = 1),
        Box::new(|p| p.steps_per_slice = MAX_STEPS_PER_SCAN),
        Box::new(|p| {
            p.frames = 192;
            p.tasks[0].frames = WINDOW;
            p.memory_len = 192 + WINDOW;
        }),
        Box::new(|p| {
            p.tasks[0].frames = WINDOW;
            p.memory_len = p.frames + WINDOW;
        }),
        Box::new(|p| p.memory_len = MAX_MEMORY_LEN),
        Box::new(move |p| p.image = vec![0; frames as usize - 192].into()),
        Box::new(|p| {
            p.tasks[0].frames = WINDOW;
            p.frames = p.memory_len - WINDOW;
        }),
        Box::new(|p| p.frames = 192 + p.image.len() as u32),
        Box::new(index(i32::MAX, 1, memory)),
        Box::new(index(i32::MIN, memory, 1)),
        Box::new(index(i32::MAX - 3, 4, 1)),
        Box::new(move |p| p.functions[0].refs[1] = memory),
        Box::new(f(0, |f| f.in_outs = 2)),
        Box::new(f(2, |f| f.window = 0)),
        Box::new(f(2, |f| f.window = FRAMES)),
        Box::new(|p| p.tasks[0].refs = 2),
        Box::new(|p| p.tasks[0].refs = MAX_TABLE as u32),
        Box::new(|p| p.tasks[0].every = MAX_TASK_EVERY),
        Box::new(move |p| {
            p.functions[1].this_size = memory;
            p.blocks[0].size = memory;
            p.blocks[1].size = memory;
        }),
        Box::new(f(0, |f| f.name = "_a".to_string())),
        Box::new(f(0, |f| f.name = "a".repeat(128))),
        Box::new(|p| p.functions[0].refs = vec![1; MAX_TABLE - 4].into()),
        Box::new(move |p| {
            p.blocks = Box::new([
                BlockInfo {
                    size: 16,
                    is: Box::new([]),
                    at: Box::default(),
                },
                BlockInfo {
                    size: memory,
                    is: Box::new([0, 5, u16::MAX]),
                    at: Box::default(),
                },
            ]);
            p.families = Box::new([
                Family {
                    in_outs: Box::new([]),
                    first: 0,
                    functions: Box::new([NO_FUNCTION, 1]),
                },
                Family {
                    in_outs: Box::new([]),
                    first: 2,
                    functions: Box::new([]),
                },
            ]);
        }),
    ];
    for (number, change) in accepted.iter().enumerate() {
        let mut program = base();
        change(&mut program);
        // The entries that a smaller memory doesn't hold.
        if program.frames == 192 {
            program.image = Box::new([]);
            program.data_end = 192;
        }
        assert_eq!(verify(&program), Ok(()), "{number}");
    }

    let refused: Vec<(Reason, Change)> = vec![
        (Reason::ScanTime, Box::new(|p| p.scan_us = MIN_SCAN_US - 1)),
        (Reason::ScanTime, Box::new(|p| p.scan_us = MAX_SCAN_US + 1)),
        (Reason::StepLimit, Box::new(|p| p.steps_per_scan = 0)),
        (
            Reason::StepLimit,
            Box::new(|p| p.steps_per_scan = MAX_STEPS_PER_SCAN + 1),
        ),
        (Reason::StepLimit, Box::new(|p| p.steps_per_slice = 0)),
        (
            Reason::StepLimit,
            Box::new(|p| p.steps_per_slice = MAX_STEPS_PER_SCAN + 1),
        ),
        (
            Reason::TooLarge,
            Box::new(|p| p.code = vec![RET; MAX_OPS + 1].into()),
        ),
        (
            Reason::TooLarge,
            Box::new(|p| p.functions[0].refs = vec![1; MAX_TABLE - 3].into()),
        ),
        (
            Reason::TooLarge,
            Box::new(|p| p.tasks[0].refs = MAX_TABLE as u32 + 1),
        ),
        (
            Reason::TooLarge,
            Box::new(|p| p.indexes = vec![p.indexes[0]; MAX_TABLE + 1].into()),
        ),
        (
            Reason::TooLarge,
            Box::new(|p| p.cases = vec![p.cases[0].clone(); MAX_TABLE + 1].into()),
        ),
        (
            Reason::TooLarge,
            Box::new(|p| p.functions = vec![p.functions[0].clone(); MAX_TABLE + 1].into()),
        ),
        (
            Reason::TooLarge,
            Box::new(|p| p.blocks = vec![p.blocks[0].clone(); MAX_TABLE + 1].into()),
        ),
        (
            Reason::TooLarge,
            Box::new(|p| p.families = vec![p.families[0].clone(); MAX_TABLE + 1].into()),
        ),
        (Reason::Marks, Box::new(|p| p.marks = Box::new([]))),
        (Reason::Marks, Box::new(|p| p.marks = Box::new([0, 0]))),
        (Reason::Areas, Box::new(|p| p.memory_len = 191)),
        (
            Reason::Areas,
            Box::new(|p| p.memory_len = MAX_MEMORY_LEN + 1),
        ),
        (Reason::Areas, Box::new(|p| p.data_end = 191)),
        (
            Reason::Areas,
            Box::new(|p| p.data_end = 193 + p.image.len() as u32),
        ),
        (Reason::Areas, Box::new(|p| p.frames = p.memory_len + 1)),
        (Reason::Areas, Box::new(|p| p.frames = 191)),
        (Reason::Areas, Box::new(|p| p.data_end = u32::MAX)),
        (
            Reason::Areas,
            Box::new(move |p| p.image = vec![0; frames as usize - 191].into()),
        ),
        (Reason::Areas, Box::new(|p| p.tasks[0].frames = 65)),
        (
            Reason::Areas,
            Box::new(|p| p.memory_len = p.frames + p.tasks[0].frames - 1),
        ),
        (Reason::Functions, Box::new(|p| p.functions = Box::new([]))),
        (Reason::Functions, Box::new(f(0, |f| f.start = 1))),
        (Reason::Functions, Box::new(f(1, |f| f.start = 0))),
        (Reason::Functions, Box::new(f(1, |f| f.end = 1))),
        (Reason::Functions, Box::new(f(1, |f| f.end = 3))),
        (Reason::Functions, Box::new(f(2, |f| f.end = 2))),
        (Reason::Functions, Box::new(f(2, |f| f.end = 4))),
        (Reason::Functions, Box::new(f(2, |f| f.end = u32::MAX))),
        (Reason::Tasks, Box::new(|p| p.tasks = Box::new([]))),
        (
            Reason::Tasks,
            Box::new(|p| {
                p.tasks = (0..=MAX_TASKS)
                    .map(|i| TaskInfo {
                        name: format!("T{i}"),
                        every: 1,
                        programs: Box::new([2]),
                        written: [0; OUTPUT_BYTES],
                        frames: 0,
                        refs: 0,
                    })
                    .collect();
            }),
        ),
        (Reason::Tasks, Box::new(|p| p.tasks[0].name = "1bad".into())),
        (Reason::Tasks, Box::new(|p| p.tasks[0].every = 0)),
        (
            Reason::Tasks,
            Box::new(|p| p.tasks[0].every = MAX_TASK_EVERY + 1),
        ),
        (
            Reason::Tasks,
            Box::new(|p| p.tasks[0].programs = Box::new([])),
        ),
        (
            Reason::Tasks,
            Box::new(|p| p.tasks[0].programs = Box::new([99])),
        ),
        (
            Reason::Tasks,
            Box::new(|p| p.tasks[0].programs = Box::new([2, 2])),
        ),
        (
            Reason::Tasks,
            Box::new(|p| {
                p.tasks[0].written[0] = 0xFE;
            }),
        ),
        (
            Reason::Tasks,
            Box::new(|p| {
                // Duplicate task name (case-insensitive)
                let second = TaskInfo {
                    name: "MAIN".to_string(),
                    every: 2,
                    programs: Box::new([0]),
                    written: [0; OUTPUT_BYTES],
                    frames: 64,
                    refs: 4,
                };
                p.tasks[0].frames = 64;
                p.tasks = Box::new([p.tasks[0].clone(), second]);
            }),
        ),
        (
            Reason::Tasks,
            Box::new(|p| {
                // Overlapping written bits across two tasks
                let mut second = TaskInfo {
                    name: "Slow".to_string(),
                    every: 2,
                    programs: Box::new([0]),
                    written: [0; OUTPUT_BYTES],
                    frames: 64,
                    refs: 4,
                };
                second.written[0] = 0x01;
                p.tasks[0].frames = 64;
                p.tasks = Box::new([p.tasks[0].clone(), second]);
            }),
        ),
        (
            Reason::Tasks,
            Box::new(|p| {
                // More than MAX_PROGRAMS total
                p.tasks[0].programs = vec![2; MAX_PROGRAMS + 1].into();
            }),
        ),
        (Reason::NoProgram, Box::new(f(2, |f| f.this_size = 1))),
        (Reason::NoProgram, Box::new(f(2, |f| f.in_outs = 1))),
        (Reason::InOuts, Box::new(f(1, |f| f.in_outs = 3))),
        (Reason::Frames, Box::new(f(2, |f| f.window = FRAMES + 1))),
        (Reason::Frames, Box::new(f(0, |f| f.window = u32::MAX))),
        (
            Reason::Frames,
            Box::new(|p| {
                p.tasks[0].frames = WINDOW - 8;
                p.memory_len = p.frames + p.tasks[0].frames;
            }),
        ),
        (Reason::RefPlaces, Box::new(|p| p.tasks[0].refs = 1)),
        (
            Reason::InstanceSize,
            Box::new(move |p| p.functions[1].this_size = memory + 1),
        ),
        (Reason::RefLength, Box::new(f(0, |f| f.refs[1] = 0))),
        (
            Reason::RefLength,
            Box::new(move |p| p.functions[0].refs[1] = memory + 1),
        ),
        (Reason::IndexTable, Box::new(index(0, 0, 1))),
        (Reason::IndexTable, Box::new(index(0, 1, 0))),
        (Reason::IndexTable, Box::new(index(0, memory + 1, 1))),
        // 2^32 bytes: 0 in 32 bits.
        (Reason::IndexTable, Box::new(index(0, 1 << 16, 1 << 16))),
        (Reason::IndexTable, Box::new(index(i32::MAX - 3, 5, 1))),
        (Reason::Blocks, Box::new(|p| p.blocks[0].size = 0)),
        (
            Reason::Blocks,
            Box::new(|p| p.extends = Box::new([("B".to_string(), "a b".to_string())])),
        ),
        (
            Reason::Blocks,
            Box::new(|p| p.extends = vec![("B".into(), "A".into()); MAX_TABLE + 1].into()),
        ),
        (
            Reason::Blocks,
            Box::new(move |p| p.blocks[0].size = memory + 1),
        ),
        (
            Reason::Blocks,
            Box::new(|p| p.blocks[1].is = Box::new([2, 1])),
        ),
        (
            Reason::Blocks,
            Box::new(|p| p.blocks[1].is = Box::new([1, 1])),
        ),
        (
            Reason::Families,
            Box::new(|p| p.families[0].in_outs = Box::new([0])),
        ),
        (
            Reason::Families,
            Box::new(move |p| p.families[0].in_outs = Box::new([memory + 1])),
        ),
        (Reason::Families, Box::new(|p| p.families[0].first = 1)),
        (
            Reason::Families,
            Box::new(|p| {
                p.families[0].first = u16::MAX;
                p.families[0].functions = Box::new([NO_FUNCTION]);
            }),
        ),
        (
            Reason::Families,
            Box::new(|p| p.families[0].functions = Box::new([3])),
        ),
        (
            Reason::Families,
            Box::new(|p| p.families[0].functions = Box::new([0])),
        ),
        (
            Reason::Families,
            Box::new(|p| p.families[0].functions = Box::new([2])),
        ),
        (
            Reason::Families,
            Box::new(|p| {
                p.blocks[0].size = 15;
            }),
        ),
        (
            Reason::Families,
            Box::new(|p| {
                p.families[0].in_outs = Box::new([8]);
            }),
        ),
        (
            Reason::Families,
            Box::new(|p| {
                p.functions[1].in_outs = 1;
                p.families[0].in_outs = Box::new([4]);
                p.families[1].in_outs = Box::new([8]);
            }),
        ),
    ];
    for (number, (reason, change)) in refused.iter().enumerate() {
        let mut program = base();
        change(&mut program);
        let expected = Err(VerifyError {
            pc: None,
            reason: *reason,
        });
        assert_eq!(verify(&program), expected, "{number}");
    }
    for name in [
        "",
        "_",
        "1a",
        "a b",
        "é",
        "a\n",
        "$IN",
        "a.",
        ".b",
        "a..b",
        "a.1",
        "a.b.c.d",
        &"a".repeat(129),
    ] {
        let mut program = base();
        program.functions[0].name = name.to_string();
        let error = verify(&program).unwrap_err();
        assert_eq!(error.reason, Reason::FunctionName, "{name}");
    }
}

/// The texts, and that no reason has been forgotten above: each stands in this file.
#[test]
fn every_reason_has_a_test_and_a_text() {
    let texts: HashSet<_> = Reason::ALL.iter().map(Reason::to_string).collect();
    assert_eq!(texts.len(), Reason::ALL.len());
    for reason in Reason::ALL {
        let name = format!("Reason::{reason:?}");
        assert!(include_str!("verify.rs").contains(&name), "{name}");
    }
    let error = main(&[RET, RET]).unwrap_err();
    let text = "instruction 3: nothing leads to this instruction";
    assert_eq!(error.to_string(), text);
}

/// 1,000,000 instructions with 60 values on the stack, many jumps and many different stacks.
#[test]
fn the_largest_program_is_accepted() {
    let mut code = vec![I; 60];
    while code.len() < MAX_OPS - 100 {
        let at = code.len() as u32;
        code.extend([address(200 + at % 1_000), Op::Zero { len: 1 }]);
        code.extend([B, Op::JumpF { to: at + 6 }, B, DROP]);
    }
    code.extend([DROP; 60]);
    code.push(RET);
    let mut builder = Builder::new();
    builder.var(&[0; 2_000]);
    builder.op(RET);
    let mut program = builder.build();
    program.functions[0].end = code.len() as u32;
    program.marks = vec![0; code.len().div_ceil(8)].into();
    program.code = code.into();
    assert_eq!(verify(&program), Ok(()));
}

#[test]
fn tasks_cannot_reach_each_others_frames_or_call_a_program() {
    let build = |make_ops: &dyn Fn(&mut Builder, u32, u32, u32, u16)| {
        let mut b = Builder::new();
        let data = b.var(&[0; 16]);
        let frames_start = data + 16;
        let t0_frame = frames_start;
        let t1_frame = frames_start + 64;

        // Function 0: helper function (non-PROGRAM)
        b.op(RET);
        let helper = b.function("Helper", 0);
        // Function 1: Prog0 (task 0)
        b.op(RET);
        let p0 = b.function("Prog0", 0);
        // Function 2: Prog1 (task 1)
        make_ops(&mut b, frames_start, t0_frame, t1_frame, p0);
        let p1 = b.function("Prog1", 0);
        let _ = helper;

        b.build_tasks(
            plc_vm::memory::DEFAULT_SCAN_US,
            10_000,
            10_000,
            vec![
                TaskInfo {
                    name: "T0".to_string(),
                    every: 1,
                    programs: Box::new([p0]),
                    written: [0; OUTPUT_BYTES],
                    frames: 64,
                    refs: 0,
                },
                TaskInfo {
                    name: "T1".to_string(),
                    every: 2,
                    programs: Box::new([p1]),
                    written: [0; OUTPUT_BYTES],
                    frames: 64,
                    refs: 0,
                },
            ],
        )
    };

    // Prog1 accessing its own frame [t1_frame..t1_frame+64) is OK!
    let own = build(&|b, _, _, t1_frame, _| {
        b.op(load(MemType::I32, t1_frame + 60)).op(DROP).op(RET);
    });
    assert_eq!(verify(&own), Ok(()));

    // Prog1 accessing task 0's frame with fixed Load/Store/Addr is refused!
    let cross_load = build(&|b, _, t0_frame, _, _| {
        b.op(load(MemType::I32, t0_frame)).op(DROP).op(RET);
    });
    assert_eq!(
        verify(&cross_load).unwrap_err().reason,
        Reason::OutsideMemory
    );

    let cross_addr = build(&|b, _, t0_frame, _, _| {
        b.op(Op::Addr { at: t0_frame })
            .op(Op::Zero { len: 1 })
            .op(RET);
    });
    assert_eq!(
        verify(&cross_addr).unwrap_err().reason,
        Reason::OutsideMemory
    );

    // Prog1 taking Addr in [0..frames_start) cannot Offset into task 0's frame!
    let straddle = build(&|b, frames_start, _, _, _| {
        b.op(Op::Addr {
            at: frames_start - 4,
        })
        .op(Op::Zero { len: 8 })
        .op(RET);
    });
    assert_eq!(verify(&straddle).unwrap_err().reason, Reason::TooShort);

    // Prog1 calling Prog0 (a PROGRAM) is refused with CallKind!
    let call_prog = build(&|b, _, _, _, p0| {
        b.op(Op::Call {
            function: p0,
            by: 0,
        })
        .op(RET);
    });
    assert_eq!(verify(&call_prog).unwrap_err().reason, Reason::CallKind);

    // Non-PROGRAM helper accessing >= program.frames is refused!
    let mut b = Builder::new();
    let data = b.var(&[0; 16]);
    let frames_start = data + 16;
    b.op(load(MemType::I32, frames_start)).op(DROP).op(RET);
    let _helper = b.function("Helper", 0);
    b.op(RET);
    let bad_helper = b.build();
    assert_eq!(
        verify(&bad_helper).unwrap_err().reason,
        Reason::OutsideMemory
    );
}

#[test]
fn virtual_calls_and_as_block_verification() {
    // AS_BLOCK requires at least block.size bytes behind the address and preserves exact reach.
    assert_eq!(
        main(&[
            address(16),
            Op::AsBlock { block: 0 },
            Op::Zero { len: 16 },
            RET
        ]),
        Ok(())
    );
    assert_eq!(
        main(&[
            address(15),
            Op::AsBlock { block: 0 },
            Op::Zero { len: 1 },
            RET
        ]),
        refused(1, Reason::TooShort)
    );
    assert_eq!(
        main(&[
            address(24),
            Op::AsBlock { block: 0 },
            Op::Zero { len: 24 },
            RET
        ]),
        Ok(())
    );
    assert_eq!(
        main(&[
            address(24),
            Op::AsBlock { block: 0 },
            Op::Zero { len: 25 },
            RET
        ]),
        refused(2, Reason::TooShort)
    );

    // CALL_V may recurse (calling a family that includes the current or later block function).
    let mut b = Builder::new();
    let var = b.var(&[0; 16]);
    b.op(Op::AddrThis { offset: 0 })
        .op(Op::CallV { family: 0, by: 0 })
        .op(RET);
    let m = b.function("SelfRec", 16);
    b.block_info(16, &[0]);
    b.family(&[], 0, &[m]);
    b.op(Op::Addr { at: var })
        .op(Op::AsBlock { block: 0 })
        .op(Op::CallV { family: 0, by: 0 })
        .op(RET);
    assert_eq!(verify(&b.build()), Ok(()));

    // CALL_V checks VAR_IN_OUT Known::Given count and byte lengths, and reserves task.refs.
    let mut prog = program(
        &[
            address(8),
            Op::RefArg { slot: 0 },
            address(16),
            Op::AsBlock { block: 0 },
            Op::CallV { family: 0, by: 0 },
            RET,
        ],
        false,
    );
    prog.functions[1].in_outs = 1;
    prog.functions[1].refs = Box::new([8, 1]);
    prog.families[0].in_outs = Box::new([8]);
    prog.families[1].in_outs = Box::new([8]);
    assert_eq!(verify(&prog), Ok(()));

    // Missing VAR_IN_OUT for CALL_V -> Reason::Given.
    let mut missing = program(
        &[
            address(16),
            Op::AsBlock { block: 0 },
            Op::CallV { family: 0, by: 0 },
            RET,
        ],
        false,
    );
    missing.functions[1].in_outs = 1;
    missing.functions[1].refs = Box::new([8, 1]);
    missing.families[0].in_outs = Box::new([8]);
    missing.families[1].in_outs = Box::new([8]);
    assert_eq!(verify(&missing), refused(2, Reason::Given));

    // Too-short VAR_IN_OUT for CALL_V -> Reason::TooShort.
    let mut short = program(
        &[
            address(7),
            Op::RefArg { slot: 0 },
            address(16),
            Op::AsBlock { block: 0 },
            Op::CallV { family: 0, by: 0 },
            RET,
        ],
        false,
    );
    short.functions[1].in_outs = 1;
    short.functions[1].refs = Box::new([8, 1]);
    short.families[0].in_outs = Box::new([8]);
    short.families[1].in_outs = Box::new([8]);
    assert_eq!(verify(&short), refused(4, Reason::TooShort));

    // task.refs must cover caller's refs + CALL_V family.in_outs.len() so REF_ARG stays in bounds.
    prog.tasks[0].refs = 2; // Main has 2 refs + 1 in_out for CALL_V -> needs 3.
    assert_eq!(
        verify(&prog),
        Err(VerifyError {
            pc: None,
            reason: Reason::RefPlaces,
        })
    );
    prog.tasks[0].refs = 3;
    assert_eq!(verify(&prog), Ok(()));
}
