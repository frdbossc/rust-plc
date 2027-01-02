//! What the compiler and the VM share: instructions, memory, blocks, lines and the machine.

use std::collections::HashSet;
use std::sync::Arc;

use allocation_counter::measure;
use plc_vm::memory::*;
use plc_vm::op::{Flow, Give, Need, Reach, Slot, StaticAccess, Take, Within, MAX_TAKES, OPS};
use plc_vm::*;

// Instructions

/// SplitMix64. The same seed gives the same sequence.
struct Rng(u64);

impl Rng {
    fn byte(&mut self) -> u8 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) as u8
    }
}

/// Many operands for every instruction, all of which `decode` accepts, with their bytes.
fn samples() -> Vec<(Op, Vec<u8>)> {
    let mut rng = Rng(1);
    let mut samples = Vec::new();
    for info in OPS {
        let mut found = 0;
        for round in 0..2_000 {
            let mut bytes = vec![info.code];
            // Small numbers reach the operands with few values.
            bytes.extend((1..info.len).map(|_| rng.byte() % if round % 2 == 0 { 8 } else { 255 }));
            if let Some(op) = Op::decode(&mut bytes.as_slice()) {
                samples.push((op, bytes));
                found += 1;
            }
        }
        assert!(found > 0, "no operands for {}", info.name);
    }
    samples
}

#[test]
fn an_instruction_has_8_bytes() {
    assert_eq!(size_of::<Op>(), 8);
}

#[test]
fn codes_and_names_are_used_once() {
    assert!(OPS.is_sorted_by(|a, b| a.code < b.code));
    let names: HashSet<_> = OPS.iter().map(|info| info.name).collect();
    assert_eq!(names.len(), OPS.len());
}

#[test]
fn every_instruction_survives_the_file() {
    for (op, bytes) in samples() {
        let info = OPS.iter().find(|info| info.code == bytes[0]).unwrap();
        assert_eq!((op.code(), op.name()), (info.code, info.name));

        let mut out = Vec::new();
        op.encode(&mut out);
        assert_eq!(out, bytes, "{op:?}");

        // It takes its own bytes and no others.
        out.push(0xEE);
        let mut rest = out.as_slice();
        assert_eq!(Op::decode(&mut rest), Some(op));
        assert_eq!(rest, [0xEE]);

        for len in 0..bytes.len() {
            assert_eq!(Op::decode(&mut &bytes[..len]), None, "{op:?} cut to {len}");
        }
    }
}

#[test]
fn unknown_codes_and_operands_are_refused() {
    let known: HashSet<_> = OPS.iter().map(|info| info.code).collect();
    for code in (0..=u8::MAX).filter(|code| !known.contains(code)) {
        assert_eq!(Op::decode(&mut [code; 16].as_slice()), None, "{code:#x}");
    }
    for bytes in [
        [0x10, 2],                        // PUSH_B with 2
        [0x22, MemType::ALL.len() as u8], // LOAD_AT
        [0x30, IntType::ALL.len() as u8], // ADD
        [0x50, Math1::ALL.len() as u8],   // MATH1_F
        [0x52, Math2::ALL.len() as u8],   // MATH2_F
        [0x54, Math3::ALL.len() as u8],   // MATH3_F
        [0x56, Cmp::ALL.len() as u8],     // CMP_F
        [0xA0, Block::ALL.len() as u8],   // BLOCK
    ] {
        assert_eq!(Op::decode(&mut bytes.as_slice()), None, "{bytes:x?}");
    }
}

/// These bytes are in files. They may only change with the version of the file format.
#[test]
fn the_bytes_of_some_instructions() {
    for (op, bytes) in [
        (Op::Ret, &[0x00][..]),
        (Op::Jump { to: 0x0102_0304 }, &[0x01, 4, 3, 2, 1]),
        (Op::Case { table: 0x0102 }, &[0x06, 2, 1]),
        (Op::PushI { value: -2 }, &[0x11, 0xFE, 0xFF, 0xFF, 0xFF]),
        (
            Op::Load {
                ty: MemType::I16,
                at: 192,
            },
            &[0x20, 3, 192, 0, 0, 0],
        ),
        (
            Op::CmpI {
                cmp: Cmp::Le,
                unsigned: true,
            },
            &[0x38, 3, 1],
        ),
        (
            Op::StrCmp {
                cmp: Cmp::Eq,
                a: 80,
                b: 20,
            },
            &[0x81, 0, 80, 20],
        ),
        (
            Op::StrToI {
                src: 80,
                ty: IntType::U64,
            },
            &[0x8F, 80, 7],
        ),
        (Op::RunBlock { block: Block::Ctud }, &[0xA0, 9]),
        (Op::RunAlarm { needs_ack: true }, &[0xA2, 1]),
    ] {
        let mut out = Vec::new();
        op.encode(&mut out);
        assert_eq!(out, bytes, "{op:?}");
    }
}

#[test]
fn stack_effects_are_consistent() {
    for (op, _) in samples() {
        if !op.operands_ok() {
            continue;
        }
        let effect = op.effect();
        let gives_any = effect.gives().contains(&Give::Any);
        assert!(!gives_any || effect.takes().contains(&Take::Any), "{op:?}");

        // Only these two make an address from an address, so they must take one.
        let from_address = effect
            .gives()
            .iter()
            .any(|g| matches!(g, Give::Address(Reach::Rest(_) | Reach::Element(_))));
        let takes_address = matches!(effect.takes().first(), Some(Take::Address(_)));
        assert!(!from_address || takes_address, "{op:?}");

        if op.flow() == Flow::Return || matches!(op.flow(), Flow::Jump(_)) {
            assert!(effect.takes().is_empty() && effect.gives().is_empty());
        }
        assert!(op.steps() >= 1, "{op:?}");
    }
}

#[test]
fn stack_effects_of_some_instructions() {
    let is = |values: &[Slot]| values.iter().map(|v| Take::Is(*v)).collect::<Vec<_>>();
    let bytes = |len| Take::Address(Need::Bytes(len));
    use Slot::{B, D, F, I};

    let effect = Op::StoreAt { ty: MemType::F64 }.effect();
    assert_eq!(effect.takes(), [Take::Is(D), bytes(8)]);
    assert_eq!(effect.gives(), []);

    let effect = Op::Index { table: 7 }.effect();
    assert_eq!(effect.takes(), [Take::Address(Need::Array(7)), Take::Is(I)]);
    assert_eq!(effect.gives(), [Give::Address(Reach::Element(7))]);

    let effect = Op::BitSet { bit: 3 }.effect();
    assert_eq!(effect.takes(), is(&[B, I]));
    assert_eq!(effect.gives(), [Give::Is(I)]);

    let effect = Op::LoopNext { ty: IntType::I16 }.effect();
    assert_eq!(effect.takes(), is(&[I, I, I]));
    assert_eq!(effect.gives(), [Give::Is(B), Give::Is(I)]);

    let effect = Op::Math2F { math: Math2::Pow }.effect();
    assert_eq!(effect.takes(), is(&[F, F]));

    // A string has one byte more than its characters.
    let effect = Op::StrReplace {
        dst: 254,
        a: 10,
        b: 20,
    }
    .effect();
    assert_eq!(
        effect.takes(),
        [bytes(11), bytes(21), Take::Is(I), Take::Is(I), bytes(255)]
    );

    let effect = Op::Mux { inputs: MAX_INPUTS }.effect();
    assert_eq!(effect.takes().len(), MAX_TAKES);
    assert_eq!(effect.takes()[..2], [Take::Is(I), Take::Any]);

    let effect = Op::RunBlock { block: Block::Ton }.effect();
    assert_eq!(effect.takes(), [bytes(32)]);
}

#[test]
fn flow_and_static_places() {
    assert_eq!(Op::Ret.flow(), Flow::Return);
    assert_eq!(Op::Jump { to: 9 }.flow(), Flow::Jump(9));
    assert_eq!(Op::Case { table: 4 }.flow(), Flow::Case(4));
    assert_eq!(Op::Call { function: 1, by: 0 }.flow(), Flow::Next);
    let branch = |keeps| Flow::Branch { to: 9, keeps };
    assert_eq!(Op::JumpF { to: 9 }.flow(), branch(false));
    assert_eq!(Op::JumpT { to: 9 }.flow(), branch(false));
    assert_eq!(Op::AndJump { to: 9 }.flow(), branch(true));
    assert_eq!(Op::OrJump { to: 9 }.flow(), branch(true));

    let ty = MemType::I32;
    let place = |within, len| {
        Some(StaticAccess {
            within,
            at: 200,
            len,
        })
    };
    assert_eq!(
        Op::Load { ty, at: 200 }.static_access(),
        place(Within::Memory, 4)
    );
    assert_eq!(
        Op::Store { ty, at: 200 }.static_access(),
        place(Within::Memory, 4)
    );
    let offset = 200;
    assert_eq!(
        Op::LoadThis { ty, offset }.static_access(),
        place(Within::This, 4)
    );
    assert_eq!(
        Op::StoreThis { ty, offset }.static_access(),
        place(Within::This, 4)
    );
    assert_eq!(
        Op::Addr { at: 200 }.static_access(),
        place(Within::Memory, 1)
    );
    assert_eq!(
        Op::AddrThis { offset }.static_access(),
        place(Within::This, 1)
    );
    let frame = Within::Frame;
    assert_eq!(
        Op::LoadFrame { ty, offset }.static_access(),
        place(frame, 4)
    );
    assert_eq!(
        Op::StoreFrame { ty, offset }.static_access(),
        place(frame, 4)
    );
    assert_eq!(Op::AddrFrame { offset }.static_access(), place(frame, 1));
    assert_eq!(Op::LoadAt { ty }.static_access(), None);
}

#[test]
fn operands_outside_their_range() {
    for (op, ok) in [
        (Op::BitGet { bit: 63 }, true),
        (Op::BitSet { bit: 64 }, false),
        (Op::Mux { inputs: 0 }, false),
        (Op::Mux { inputs: 16 }, true),
        (Op::Mux { inputs: 17 }, false),
        (Op::Copy { len: 0 }, false),
        (Op::Zero { len: 1 }, true),
        (Op::StrLen { src: 0 }, false),
        (Op::StrLen { src: 254 }, true),
        (Op::StrCopy { dst: 255, src: 1 }, false),
        (Op::StrConcat { dst: 9, a: 9, b: 0 }, false),
    ] {
        assert_eq!(op.operands_ok(), ok, "{op:?}");
    }
}

#[test]
fn steps_grow_with_the_work() {
    for (op, steps) in [
        (Op::Now, 1),
        (Op::Copy { len: 63 }, 1),
        (Op::Copy { len: 6_400 }, 101),
        (Op::StrFind { a: 254, b: 254 }, 8 + 1_008),
        (
            Op::StrConcat {
                dst: 80,
                a: 40,
                b: 40,
            },
            18,
        ),
        (Op::DToStr { dst: 24 }, 64),
        (Op::Math1D { math: Math1::Sqrt }, 2),
        (Op::Math1D { math: Math1::Sin }, 16),
        (Op::Math2D { math: Math2::Mul }, 1),
        (Op::RunBlock { block: Block::Ton }, 4),
        (Op::RunAlarm { needs_ack: false }, 4),
    ] {
        assert_eq!(op.steps(), steps, "{op:?}");
    }
}

// Memory

#[test]
fn addresses_that_exist() {
    use Area::{Input, Output};
    for (area, byte, len, exists) in [
        (Input, 0, 1, true),
        (Input, 7, 1, true),
        (Input, 8, 1, false),
        (Input, 7, 2, false), // %IW7
        (Input, 6, 4, false), // %ID6
        (Input, 63, 2, false),
        (Input, 65, 2, true), // %IW65: two channels
        (Input, 78, 4, true), // an analog input and an encoder
        (Input, 92, 4, true),
        (Input, 93, 4, false),
        (Input, 96, 1, false),
        (Output, 7, 1, true),
        (Output, 78, 2, true),
        (Output, 79, 2, false),
        (Output, 80, 1, false), // %QB80
        (Input, 0, 0, false),
        (Input, 0, u32::MAX, false),
        (Input, u32::MAX, 4, false),
    ] {
        assert_eq!(area.exists(byte, len), exists, "{area:?} {byte} {len}");
    }
}

#[test]
fn channels_have_a_place_in_the_memory() {
    assert_eq!(ANALOG_INPUTS.byte(2), Some(68));
    assert_eq!(ENCODERS.byte(3), Some(92));
    assert_eq!(ENCODERS.byte(4), None);
    assert_eq!(ANALOG_OUTPUTS.byte(7), Some(78));
    assert_eq!(Area::Input.address(80), 80);
    assert_eq!(Area::Output.address(64), 160);

    // Inputs, outputs and variables don't overlap.
    let bytes = |area| match area {
        Area::Input => INPUT_BYTES as u32,
        Area::Output => OUTPUT_BYTES as u32,
    };
    for channels in IO_MAP {
        assert!(channels.start + channels.count * channels.size <= bytes(channels.area));
    }
    const { assert!(OUTPUTS_START as usize == INPUT_BYTES) };
    const { assert!(OUTPUTS_START as usize + OUTPUT_BYTES <= DATA_START as usize) };
    assert_eq!(DATA_START % 8, 0);
}

#[test]
fn aligning() {
    for (offset, align, expected) in [(0, 8, 0), (1, 8, 8), (8, 8, 8), (5, 1, 5), (7, 2, 8)] {
        assert_eq!(align_up(offset, align), expected);
    }
}

// Blocks

#[test]
fn members_of_blocks_are_aligned_and_do_not_overlap() {
    for &block in Block::ALL {
        let mut used = vec![false; block.size() as usize];
        for member in block.members() {
            let size = member.ty.size();
            assert_eq!(member.offset % size, 0, "{block:?} {}", member.name);
            for byte in member.offset..member.offset + size {
                let used = &mut used[byte as usize];
                assert!(!*used, "{block:?} {}", member.name);
                *used = true;
            }
        }
        let align = block.members().iter().map(|m| m.ty.size()).max();
        assert_eq!(align, Some(block.align()), "{block:?}");
        assert_eq!(block.size() % block.align(), 0, "{block:?}");
    }
}

#[test]
fn hidden_members_have_a_name_that_no_program_can_use() {
    for &block in Block::ALL {
        for member in block.members() {
            assert_eq!(member.name.starts_with('$'), member.flags.hidden);
            assert!(!member.flags.clock || member.flags.hidden);
            let kinds = [member.flags.input, member.flags.output, member.flags.hidden];
            assert_eq!(kinds.into_iter().filter(|kind| *kind).count(), 1);
        }
        let names: HashSet<_> = block.members().iter().map(|m| m.name).collect();
        assert_eq!(names.len(), block.members().len(), "{block:?}");
    }
}

/// Inputs and outputs as in chapter 9 of `docs/language.md`.
#[test]
fn parameters_of_blocks() {
    let timer = "IN BOOL, PT TIME => Q BOOL, ET TIME";
    let edge = "CLK BOOL => Q BOOL";
    for (name, expected) in [
        ("TON", timer),
        ("TOF", timer),
        ("TP", timer),
        ("R_TRIG", edge),
        ("F_TRIG", edge),
        ("SR", "S1 BOOL, R BOOL => Q1 BOOL"),
        ("RS", "S BOOL, R1 BOOL => Q1 BOOL"),
        ("CTU", "CU BOOL, R BOOL, PV INT => Q BOOL, CV INT"),
        ("CTD", "CD BOOL, LD BOOL, PV INT => Q BOOL, CV INT"),
        (
            "CTUD",
            "CU BOOL, CD BOOL, R BOOL, LD BOOL, PV INT => QU BOOL, QD BOOL, CV INT",
        ),
        (
            "ALARM",
            "Signal BOOL, Delay TIME, Ack BOOL => Active BOOL, Waiting BOOL",
        ),
    ] {
        let block = Block::from_name(&name.to_lowercase()).unwrap();
        assert_eq!(block.name(), name);
        let list = |wanted: fn(&Flags) -> bool| {
            let members = block.members().iter().filter(|m| wanted(&m.flags));
            let texts: Vec<_> = members
                .map(|m| format!("{} {}", m.name, m.ty.name()))
                .collect();
            texts.join(", ")
        };
        let text = format!("{} => {}", list(|f| f.input), list(|f| f.output));
        assert_eq!(text, expected);
    }
    assert_eq!(Block::from_name("PID"), None);
    assert_eq!(Block::Ton.offset("ET"), Some(16));
    assert_eq!(Block::Ton.offset("CV"), None);
}

// Types

#[test]
fn elementary_types() {
    use Elementary::*;
    for (ty, size, int, value) in [
        (Bool, 1, None, Slot::B),
        (Byte, 1, Some(IntType::U8), Slot::I),
        (Sint, 1, Some(IntType::I8), Slot::I),
        (Word, 2, Some(IntType::U16), Slot::I),
        (Int, 2, Some(IntType::I16), Slot::I),
        (Dint, 4, Some(IntType::I32), Slot::I),
        (Lword, 8, Some(IntType::U64), Slot::I),
        (Ulint, 8, Some(IntType::U64), Slot::I),
        (Lint, 8, Some(IntType::I64), Slot::I),
        (Time, 8, Some(IntType::I64), Slot::I),
        (Real, 4, None, Slot::F),
        (Lreal, 8, None, Slot::D),
    ] {
        assert_eq!(ty.size(), size, "{ty:?}");
        assert_eq!(ty.int_type(), int, "{ty:?}");
        assert_eq!(ty.mem_type().slot(), value, "{ty:?}");
    }
    for ty in Elementary::ALL {
        if let Some(int) = ty.int_type() {
            assert_eq!(int.bits(), ty.size() * 8, "{ty:?}");
        }
    }
}

// Lines and the source hash

#[test]
fn from_an_instruction_to_its_line() {
    let entry = |pc, file, line| LineEntry { pc, file, line };
    let lines = Lines {
        files: vec!["src/a.st".to_string(), "src/b.st".to_string()],
        entries: vec![entry(0, 1, 5), entry(3, 1, 6), entry(10, 0, 2)],
    };
    for (pc, expected) in [
        (0, ("src/b.st", 5)),
        (2, ("src/b.st", 5)),
        (3, ("src/b.st", 6)),
        (9, ("src/b.st", 6)),
        (10, ("src/a.st", 2)),
        (u32::MAX, ("src/a.st", 2)),
    ] {
        assert_eq!(lines.find(pc), Some(expected), "{pc}");
    }
    assert_eq!(Lines::default().find(0), None);
}

#[test]
fn the_source_hash_covers_names_and_borders_but_not_the_order() {
    let hash = |files: &[(&str, &str)]| {
        let files: Vec<_> = files
            .iter()
            .map(|(path, text)| (path.to_string(), text.as_bytes().to_vec()))
            .collect();
        source_hash(&files)
    };
    let expected = hash(&[("a", "1"), ("b", "2")]);
    assert_eq!(hash(&[("b", "2"), ("a", "1")]), expected);
    for other in [
        hash(&[("a", "2"), ("b", "1")]),
        hash(&[("a", "1b"), ("", "2")]),
        hash(&[("a", "12")]),
        hash(&[("a", "1")]),
    ] {
        assert_ne!(other, expected);
    }
}

#[test]
fn the_source_hash_is_the_same_with_other_line_ends() {
    let hash = |text: &str| source_hash(&[("a".to_string(), text.as_bytes().to_vec())]);
    let expected = hash("a\n\nb\n");
    assert_eq!(hash("a\r\n\r\nb\r\n"), expected);
    assert_eq!(hash("a\r\n\nb\n"), expected);
    // A CR that ends a line by itself stays what it is.
    for other in [
        "a\r\rb\r",
        "a\n\nb\n\r",
        "a\n\nb",
        "\ra\n\nb\n",
        "a\r\r\n\nb\n",
    ] {
        assert_ne!(hash(other), expected, "{other:?}");
    }
}

// Faults

#[test]
fn run_time_errors_have_the_codes_of_the_language() {
    let codes = VmError::ALL.map(VmError::code);
    assert_eq!(
        codes,
        ["F0001", "F0002", "F0003", "F0004", "F0005", "F0006", "F0007", "F0008"]
    );
}

// The machine

/// A program that does nothing, with `image` as its variables.
fn program(image: &[u8], data: u32) -> Arc<Program> {
    Arc::new(Program {
        id: 0,
        scan_us: DEFAULT_SCAN_US,
        steps_per_scan: 1_000,
        steps_per_slice: DEFAULT_STEPS_PER_SLICE,
        memory_len: DATA_START + image.len() as u32 + 16,
        data_end: DATA_START + data,
        frames: DATA_START + image.len() as u32,
        code: Box::new([Op::Ret]),
        marks: Box::new([1]),
        functions: Box::new([Function {
            name: "Main".to_string(),
            start: 0,
            end: 1,
            this_size: 0,
            window: 16,
            in_outs: 0,
            refs: Box::new([]),
        }]),
        tasks: Box::new([TaskInfo {
            name: "Main".to_string(),
            every: 1,
            programs: Box::new([0]),
            written: [0; OUTPUT_BYTES],
            frames: 16,
            refs: 0,
        }]),
        numbers: Box::new([]),
        indexes: Box::new([]),
        cases: Box::new([]),
        blocks: Box::new([]),
        families: Box::new([]),
        extends: Box::new([]),
        image: image.into(),
        written: [0; OUTPUT_BYTES],
    })
}

fn variables(machine: &Machine) -> &[u8] {
    &machine.data()[DATA_START as usize..]
}

#[test]
fn a_new_machine_has_the_start_values() {
    // Four bytes of variables, then two of constants.
    let machine = Machine::new(program(&[1, 2, 3, 4, 8, 9], 4));
    assert_eq!(variables(&machine), [1, 2, 3, 4]);
    assert!(machine.data()[..DATA_START as usize]
        .iter()
        .all(|b| *b == 0));
    assert_eq!(machine.now_ns(), 0);
}

#[test]
fn only_variables_can_be_written() {
    let mut machine = Machine::new(program(&[1, 2, 3, 4, 8, 9], 4));
    assert!(machine.write(DATA_START + 2, &[7, 7]));
    assert_eq!(variables(&machine), [1, 2, 7, 7]);
    for (at, len) in [
        (0, 1),
        (OUTPUTS_START, 1),
        (DATA_START - 1, 2),
        (DATA_START + 3, 2), // the last byte is a constant
        (DATA_START + 4, 1),
        (u32::MAX, 1),
    ] {
        assert!(!machine.write(at, &vec![5; len]), "{at} {len}");
    }
    assert_eq!(variables(&machine), [1, 2, 7, 7]);
}

#[test]
fn a_new_program_takes_over_the_values_and_the_time() {
    let mut old = Machine::new(program(&[1, 2, 3, 4], 4));
    old.set_now_ns(5_000);
    let mut new = Machine::new(program(&[10, 20, 30, 40, 50, 60], 6));
    let range = |from, to, len| CopyRange {
        from: DATA_START + from,
        to: DATA_START + to,
        len,
    };
    let mut plan = CopyPlan {
        links: LinkPlan::default(),
        ranges: Box::new([
            range(0, 4, 2),
            range(3, 0, 1),
            // Outside one of the two: left out.
            range(19, 0, 2),
            range(0, 21, 2),
            range(u32::MAX - DATA_START, 0, 1),
        ]),
    };
    let work = measure(|| new.take_over(&old, &mut plan));
    assert_eq!(work.count_total, 0, "the scan must not allocate");
    assert_eq!(variables(&new), [4, 20, 30, 40, 1, 2]);
    assert_eq!(new.now_ns(), 5_000);
    assert_eq!(variables(&old), [1, 2, 3, 4]);
}
