//! The `.plcb` file, and the message of an error in a program.

use std::sync::Arc;

use allocation_counter::measure;
use plc_vm::memory::DATA_START;
use plc_vm::{
    plan, verify, AlarmClass, Alarms, Artifact, ArtifactError, Block, Elementary, Filter, Flags,
    IntType, IoBytes, Kind, LineEntry, Lines, Machine, MemType, Numbered, Op, Place, Symbols,
    TypeDef, TypeId, VmError, VmFault,
};

use crate::alarms::text;
use crate::builder::{call_fb, load, Builder};
use crate::names::{Names, RETAIN};
use crate::random::{random_program, run_faults};
use crate::Rng;

/// Symbols with every kind of type.
fn symbols() -> (Symbols, Alarms, u32) {
    let mut n = Names::new();
    let bool = n.elementary(Elementary::Bool);
    let dint = n.elementary(Elementary::Dint);
    let string = n.text(20);
    let mode = n.enumeration("Mode", &[("Off", 0), ("Auto", 10)]);
    let ton = n.standard(Block::Ton);
    let alarm = n.standard(Block::Alarm);
    let motor = n.structure(
        "Motor",
        Kind::Block,
        &[
            ("On", bool, Flags::INPUT),
            ("Busy", bool, Flags::OUTPUT),
            ("Delay", ton, Flags::NONE),
            ("Mode", mode, RETAIN),
            ("Stuck", alarm, Flags::NONE),
        ],
    );
    let motors = n.array(&[(1, 2), (-1, -1)], motor);
    n.global("Name", string, RETAIN);
    n.global("Power", alarm, RETAIN);
    n.var("Count", dint, RETAIN);
    n.var("Motors", motors, Flags::NONE);
    n.at("Start", bool, Place::Bit(3, 7));
    let end = n.end;
    let alarms = vec![
        text(None, 1, AlarmClass::Warning, "No power, é"),
        text(Some(motor), 4, AlarmClass::Error, "It is stuck"),
    ];
    (n.build(), Alarms(alarms), end)
}

fn entry(pc: u32, file: u16, line: u32) -> LineEntry {
    LineEntry { pc, file, line }
}

/// A random program with room for the symbols.
fn artifact(rng: &mut Rng) -> Artifact {
    let (mut symbols, alarms, end) = symbols();
    let mut program = random_program(rng);
    while program.data_end < end {
        program = random_program(rng);
    }
    // The same numbers in both, for types that no variable has.
    for (n, block) in program.blocks.iter_mut().enumerate() {
        let ty = TypeId(symbols.types.len() as u32);
        symbols.types.push(TypeDef::Structure {
            name: format!("Numbered{n}"),
            kind: Kind::Block,
            size: block.size,
            members: Vec::new(),
        });
        symbols.numbered.push(Numbered { ty, is: vec![ty] });
        block.is = Box::new([ty.0 as u16]);
    }
    program.set_places(&symbols).unwrap();
    let last = program.code.len() as u32 - 1;
    let mut source_hash = [0; 32];
    rng.fill(&mut source_hash);
    Artifact {
        alarms: Arc::new(alarms),
        program: Arc::new(program),
        symbols: Arc::new(symbols),
        lines: Arc::new(Lines {
            files: vec!["src/a.st".to_string(), "src/sub/é.st".to_string()],
            entries: vec![entry(0, 1, 3), entry(last, 0, 70_000)],
        }),
        source_hash,
    }
}

/// Bit by bit, as in the definition.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// Makes the CRC right again.
fn sealed(mut parts: Vec<u8>) -> Vec<u8> {
    parts.extend(crc32(&parts).to_le_bytes());
    parts
}

fn without_crc(file: &[u8]) -> Vec<u8> {
    file[..file.len() - 4].to_vec()
}

#[test]
fn a_file_goes_out_and_in_unchanged() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    let mut rng = Rng(1);
    for _ in 0..200 {
        let mut artifact = artifact(&mut rng);
        let file = artifact.encode();
        assert_eq!(sealed(without_crc(&file)), file);
        let read = Artifact::decode(&file).unwrap();
        // The number of the program comes from the file.
        let id = crc32(&without_crc(&file));
        assert_eq!(read.program.id, id);
        Arc::make_mut(&mut artifact.program).id = id;
        assert_eq!(read, artifact);
        assert_eq!(read.encode(), file);
    }
}

/// A file of which one list has `count` times these bytes. The lists have the order of the file:
/// code, marks, functions, tasks, numbers, indexes, cases, blocks, families, extends, image, types, roots, numbered,
/// files, lines and alarms.
fn file_with(list: usize, count: usize, item: &[u8]) -> Vec<u8> {
    let mut file = b"PLCB\x08\x00".to_vec();
    // The hash of the source, scan_us, steps_per_scan, steps_per_slice, memory_len, data_end, frames.
    file.extend([0; 32 + 6 * 4]);
    for i in 0..17 {
        if i == 11 {
            file.extend([0; 80]);
        }
        let count = if i == list { count } else { 0 };
        file.extend((count as u32).to_le_bytes());
        file.extend(item.repeat(count));
    }
    sealed(file)
}

/// What is small in the file and large in memory. Some lists are read to their end, and the file
/// is refused afterwards. The others have too many items, and are refused before that.
#[test]
fn the_memory_for_a_file_is_a_few_times_its_length() {
    const LEN: usize = 32 * 1024 * 1024;
    let enumeration = |n: usize| {
        // A type `a` with `n` values without a name.
        let mut item = vec![2, 1, 0, 0, 0, b'a'];
        item.extend((n as u32).to_le_bytes());
        item.extend([0; 6].repeat(n));
        item
    };
    let (many, one) = (enumeration(1_000), enumeration(LEN / 6));
    // The last field: the list is read to its end.
    let mut refs = vec![0; 24];
    refs.extend((LEN as u32 / 4).to_le_bytes());
    refs.resize(LEN + 28, 1);
    let task_item = [0u8; 100];
    // Oversized nested lists inside a single BlockInfo or Family: refused immediately.
    let mut big_block_is = vec![16, 0, 0, 0];
    big_block_is.extend((LEN as u32 / 2).to_le_bytes());
    big_block_is.resize(LEN + 8, 0);
    let mut big_family_funcs = vec![0; 6];
    big_family_funcs.extend((LEN as u32 / 2).to_le_bytes());
    big_family_funcs.resize(LEN + 10, 0);
    let cases: [(usize, &[u8], bool); 23] = [
        (0, &[0], false),
        (1, &[0], false),
        (2, &[0; 28], false),
        (2, &refs, true),
        (3, &task_item, false),
        (4, &[0; 8], true),
        (5, &[0; 12], true),
        (6, &[0; 9], false),
        (7, &[0; 8], false),
        (7, &big_block_is, false),
        (8, &[0; 10], false),
        (8, &big_family_funcs, false),
        (9, &[0; 8], false),
        (10, &[0], true),
        (11, &[0, 0], false),
        (11, &[3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], false),
        (11, &many, false),
        (11, &one, false),
        (12, &[0; 14], false),
        (13, &[0; 8], false),
        (14, &[0; 4], false),
        (15, &[0; 10], true),
        (16, &[0; 10], false),
    ];
    for (list, item, is_read) in cases {
        let file = file_with(list, (LEN / item.len()).max(1), item);
        let mut result = None;
        let used = measure(|| result = Some(Artifact::decode(&file).map(drop)));
        assert!(result.unwrap().is_err(), "list {list}");
        // A list that grows is there twice for a moment.
        let most = 4 * file.len() as u64;
        assert!(
            used.bytes_max < most,
            "list {list}: {} bytes",
            used.bytes_max
        );
        assert_eq!(
            used.bytes_max >= file.len() as u64 / 4 * 3,
            is_read,
            "list {list}: {} bytes",
            used.bytes_max
        );
    }
    // As many items as are allowed.
    // A global variable, of class 0, with a text of 254 characters.
    let mut alarm = vec![0, 0, 0, 0, 0, 0, 254, 0, 0, 0];
    alarm.extend([b'a'; 254]);
    let most: [(usize, usize, &[u8]); 11] = [
        (0, 1_000_000, &[0]),
        (2, 65_536, &[0; 28]),
        (6, 65_536, &[0; 9]),
        (7, 65_536, &[0; 8]),
        (8, 65_536, &[0; 10]),
        (9, 65_536, &[0; 8]),
        (11, 65_536, &[0, 0]),
        (11, 1, &enumeration(249_999)),
        (12, 250_000, &[0; 14]),
        (13, 65_536, &[0; 8]),
        (16, 5_000, &alarm),
    ];
    for (list, count, item) in most {
        let file = file_with(list, count, item);
        let used = measure(|| assert!(Artifact::decode(&file).is_err()));
        assert!(
            (1024 * 1024..32 * 1024 * 1024).contains(&used.bytes_max),
            "{count} in list {list}: {} bytes",
            used.bytes_max
        );
    }
    // A number of items that aren't there.
    for list in 0..17 {
        let mut file = without_crc(&file_with(list, 0, &[]));
        let at = 6 + 32 + 6 * 4 + 4 * list + if list >= 11 { 80 } else { 0 };
        file[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        let file = sealed(file);
        let used = measure(|| assert!(Artifact::decode(&file).is_err()));
        assert!(used.bytes_max < 10_000);
    }
}

/// These bytes are in files. They may only change together with the version.
#[test]
fn the_bytes_of_a_small_file() {
    let mut b = Builder::new();
    b.mark().op(Op::Ret);
    let mut program = b.build();
    program.memory_len = 300;
    program.written = [7; 80];
    program.tasks[0].written = [7; 80];
    program.tasks[0].frames = 104;
    let artifact = Artifact {
        alarms: Arc::default(),
        program: Arc::new(program),
        symbols: Arc::new(Names::new().build()),
        lines: Arc::new(Lines {
            files: vec!["a".to_string()],
            entries: vec![entry(0, 0, 9)],
        }),
        source_hash: [5; 32],
    };
    let mut expected = b"PLCB\x08\x00".to_vec();
    expected.extend([5; 32]);
    let name = [4, 0, 0, 0, b'M', b'a', b'i', b'n'];
    // scan_us, steps_per_scan, steps_per_slice, memory_len, data_end, frames, code.len
    for number in [1_000u32, 100_000, 100_000, 300, 192, 192, 1] {
        expected.extend(number.to_le_bytes());
    }
    expected.push(0); // RET
    expected.extend([1, 0, 0, 0, 1]); // marks: 1 byte, bit 0 set
    expected.extend([1, 0, 0, 0]); // 1 function
    expected.extend(name);
    expected.extend([0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0]); // start, end, this_size
    expected.extend([64, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // window, in_outs, refs
    expected.extend([1, 0, 0, 0]); // 1 task
    expected.extend(name);
    expected.extend([1, 0, 0, 0]); // every = 1
    expected.extend([1, 0, 0, 0, 0, 0]); // programs = [0u16]
    expected.extend([7; 80]); // task.written
    expected.extend([104, 0, 0, 0, 0, 0, 0, 0]); // frames = 104, refs = 0
    expected.extend([0; 7 * 4]); // numbers, indexes, cases, blocks, families, extends and image
    expected.extend([7; 80]); // program.written
    expected.extend([1, 0, 0, 0, 3]); // one type, a structure
    expected.extend(name);
    expected.extend([2, 0, 0, 0, 0, 0, 0, 0, 0]);
    expected.extend([1, 0, 0, 0]);
    expected.extend(name);
    expected.extend([0; 4 + 5 + 1]);
    expected.extend([0; 4]); // no types with a number
    expected.extend([1, 0, 0, 0, 1, 0, 0, 0, b'a']);
    expected.extend([1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0]);
    expected.extend([0; 4]); // no alarms
    assert_eq!(artifact.encode(), sealed(expected));
    assert!(Artifact::decode(&artifact.encode()).is_ok());
}

#[test]
fn round_trip_with_blocks_and_families() {
    let mut b = Builder::new();
    let inst = b.var(&[0; 16]);
    b.op(Op::PushI { value: 42 })
        .op(Op::StoreThis {
            ty: MemType::I32,
            offset: 0,
        })
        .op(Op::Ret);
    let m = b.function("Method", 16);
    // The types of the symbols below.
    let blk = b.block_info(16, &[1, 2]);
    let fam = b.family(&[], 0, &[m]);
    b.op(Op::Addr { at: inst })
        .op(Op::AsBlock { block: blk })
        .op(Op::CallV { family: fam, by: 0 })
        .op(Op::Ret);
    let mut n = Names::new();
    let dint = n.elementary(Elementary::Dint);
    let device = n.add(TypeDef::Interface {
        name: "Device".to_string(),
    });
    let members = ["a", "b", "c", "d"].map(|name| (name, dint, Flags::NONE));
    let block = n.structure("Block", Kind::Block, &members);
    assert_eq!(n.var("x", block, Flags::NONE), inst);
    n.number(block, &[device]);
    let symbols = n.build();
    let mut program = b.build();
    program.set_places(&symbols).unwrap();
    assert_eq!(program.blocks[0].at.len(), 1);
    verify(&program).unwrap();
    let artifact = Artifact {
        alarms: Arc::default(),
        program: Arc::new(program),
        symbols: Arc::new(symbols),
        lines: Arc::new(Lines {
            files: vec!["src/a.st".to_string()],
            entries: vec![entry(0, 0, 1)],
        }),
        source_hash: [9; 32],
    };
    let bytes = artifact.encode();
    let decoded = Artifact::decode(&bytes).unwrap();
    assert_eq!(decoded.program.blocks, artifact.program.blocks);
    assert_eq!(decoded.program.families, artifact.program.families);
    assert_eq!(decoded.encode(), bytes);
    let mut machine = Machine::new(decoded.program.clone());
    machine.scan(0, &mut IoBytes::default()).unwrap();
    assert_eq!(
        i32::from_le_bytes(
            machine.data()[inst as usize..inst as usize + 4]
                .try_into()
                .unwrap()
        ),
        42
    );
}

#[test]
fn other_files_are_refused() {
    let file = artifact(&mut Rng(2)).encode();
    let error = |bytes: &[u8]| Artifact::decode(bytes).unwrap_err();
    assert_eq!(error(b""), ArtifactError::NotPlcb);
    assert_eq!(error(b"PK\x03\x04 and so on"), ArtifactError::NotPlcb);
    let mut old = file.clone();
    for version in [1, 2, 3, 4, 5, 6, 7, 9] {
        old[4] = version;
        assert_eq!(error(&old), ArtifactError::Version(version.into()));
        let text = format!(
            "the file has format {version} and this PLC needs 8: build the project again with the \
             plcctl of this PLC"
        );
        assert_eq!(error(&old).to_string(), text);
    }

    // One byte is wrong, or the end is missing.
    for at in 6..file.len() {
        let mut bytes = file.clone();
        bytes[at] ^= 0x10;
        assert_eq!(error(&bytes), ArtifactError::Checksum, "{at}");
    }
    for len in 0..file.len() {
        let expected = match len {
            0..4 => ArtifactError::NotPlcb,
            _ => ArtifactError::Checksum,
        };
        assert_eq!(error(&file[..len]), expected, "{len}");
    }

    // The same with a CRC that is right.
    let parts = without_crc(&file);
    for len in 6..parts.len() {
        let cut = sealed(parts[..len].to_vec());
        assert_eq!(error(&cut), ArtifactError::Malformed, "{len}");
    }
    let longer = sealed([&parts[..], &[0]].concat());
    assert_eq!(error(&longer), ArtifactError::Malformed);
}

#[test]
fn the_table_of_lines_is_checked() {
    let artifact = artifact(&mut Rng(3));
    let len = artifact.program.code.len() as u32;
    let files = || vec!["a.st".to_string(), "b.st".to_string()];
    let with = |files, entries: &[LineEntry]| {
        let lines = Lines {
            files,
            entries: entries.to_vec(),
        };
        let artifact = Artifact {
            lines: Arc::new(lines),
            ..artifact.clone()
        };
        Artifact::decode(&artifact.encode()).err()
    };
    let last = entry(len - 1, 1, 2);
    assert_eq!(with(files(), &[entry(0, 0, 1), last]), None);
    for entries in [
        &[][..],
        &[entry(1, 0, 1)],
        &[entry(0, 0, 1), entry(len, 1, 2)],
        &[entry(0, 0, 0)],
        &[entry(0, 2, 1)],
        &[entry(0, 0, 1), entry(0, 0, 2)],
        &[entry(0, 0, 1), entry(2, 0, 2), entry(1, 0, 3)],
    ] {
        assert_eq!(
            with(files(), entries),
            Some(ArtifactError::Lines),
            "{entries:?}"
        );
    }
    for name in ["", "a\n.st"] {
        let files = vec![name.to_string()];
        assert_eq!(with(files, &[entry(0, 0, 1)]), Some(ArtifactError::Lines));
    }
}

/// A number of items that is wrong doesn't make `decode` reserve memory for it.
#[test]
fn memory_for_decode_is_limited_by_the_file() {
    let parts = without_crc(&artifact(&mut Rng(4)).encode());
    for at in 6..parts.len() - 4 {
        for number in [u32::MAX, parts.len() as u32] {
            let mut parts = parts.clone();
            parts[at..at + 4].copy_from_slice(&number.to_le_bytes());
            let file = sealed(parts);
            let work = measure(|| drop(std::hint::black_box(Artifact::decode(&file))));
            let limit = 200 * file.len() as u64;
            assert!(work.bytes_max < limit, "{at}: {} bytes", work.bytes_max);
        }
    }
}

/// Changed bytes with a CRC that is right. What `decode` accepts must run, and its symbols must
/// be safe to use.
#[test]
fn changed_files_are_refused_or_run() {
    let mut rng = Rng(5);
    let mut accepted = 0;
    let mut refused = [0; 5];
    for _ in 0..12_000 {
        let artifact = artifact(&mut rng);
        let mut parts = without_crc(&artifact.encode());
        for _ in 0..1 + rng.below(3) {
            let at = 6 + 32 + rng.below(parts.len() - 6 - 32);
            let old = parts[at];
            let random = rng.next() as u8;
            parts[at] = *rng.pick(&[random, old ^ 1, old.wrapping_add(1), old.wrapping_sub(1), 0]);
        }
        match Artifact::decode(&sealed(parts)) {
            Ok(changed) => {
                accepted += 1;
                let mut program = changed.program.clone();
                let steps = program.steps_per_scan.min(3_000);
                Arc::make_mut(&mut program).steps_per_scan = steps;
                let ends = run_faults(&mut rng, &program);
                for fault in ends.into_iter().flatten() {
                    if fault.error == VmError::Internal {
                        assert!(
                            matches!(
                                program.code.get(fault.pc as usize),
                                Some(
                                    Op::CallV { .. }
                                        | Op::ToRef
                                        | Op::Deref { .. }
                                        | Op::Cast { .. }
                                )
                            ),
                            "unexpected F0005 at pc {}:\n{program}",
                            fault.pc
                        );
                    }
                }
                use_symbols(&changed, &artifact);
            }
            Err(ArtifactError::Malformed) => refused[0] += 1,
            Err(ArtifactError::Program(_)) => refused[1] += 1,
            Err(ArtifactError::Symbols(_)) => refused[2] += 1,
            Err(ArtifactError::Lines) => refused[3] += 1,
            Err(ArtifactError::Alarms) => refused[4] += 1,
            Err(other) => panic!("{other}"),
        }
    }
    println!("{accepted} accepted, refused: {refused:?}");
    assert!(accepted > 2_000 && refused.iter().all(|count| *count > 50));
}

/// Everything that uses symbols from a file.
fn use_symbols(changed: &Artifact, original: &Artifact) {
    let mut machine = Machine::new(changed.program.clone());
    let old = Machine::new(original.program.clone());
    for only in [Filter::All, Filter::Retained] {
        let (mut there, _) = plan(&original.symbols, &changed.symbols, only).unwrap();
        machine.take_over(&old, &mut there);
        let ends = there.ranges.iter().map(|range| range.to + range.len);
        assert!(ends.max().unwrap_or(0) <= changed.program.data_end);
        plan(&changed.symbols, &original.symbols, only).unwrap();
    }
    for alarm in changed.alarms.list(&changed.symbols) {
        for at in [alarm.active, alarm.waiting] {
            assert!(machine.data().get(at as usize).is_some(), "{}", alarm.path);
        }
        let path = &alarm.path;
        assert!(changed.symbols.find(path).is_some(), "{path}");
    }
    for (path, leaf) in changed.symbols.leaves("") {
        assert_eq!(changed.symbols.find(&path), Some(leaf), "{path}");
        assert!(
            changed.symbols.read(&leaf, machine.data()).is_some(),
            "{path}"
        );
    }
}

#[test]
fn random_bytes_are_refused() {
    let mut rng = Rng(6);
    for _ in 0..20_000 {
        let mut bytes = b"PLCB\x08\x00".to_vec();
        bytes.resize(6 + 32 + rng.below(300), 0);
        rng.fill(&mut bytes[6..]);
        if rng.one_in(2) {
            // Small numbers get further.
            bytes[38..].iter_mut().for_each(|byte| *byte %= 3);
        }
        assert!(Artifact::decode(&sealed(bytes)).is_err());
    }
}

/// The two examples of R-11.1.2, and the other errors.
#[test]
fn messages_of_errors_in_a_program() {
    let mut n = Names::new();
    let bool = n.elementary(Elementary::Bool);
    let dint = n.elementary(Elementary::Dint);
    let trigger = n.standard(Block::RTrig);
    // The first member has the same address as the block around it.
    let inner = n.structure("Inner", Kind::Block, &[("n", dint, Flags::NONE)]);
    let mixer = n.structure(
        "Mixer",
        Kind::Block,
        &[
            ("inner", inner, Flags::NONE),
            ("edge", trigger, Flags::NONE),
        ],
    );
    let mixers = n.array(&[(1, 3)], mixer);
    let grid = n.array(&[(0, 1), (-1, 1)], mixer);
    n.global("g", bool, Flags::NONE);
    let grid = n.global("Grid", grid, Flags::NONE);
    let mixers = n.var("mixers", mixers, Flags::NONE);
    let data_end = n.end;
    let symbols = n.build();
    assert_eq!(symbols.check(data_end), Ok(()));
    let size = match &symbols.types[mixer.0 as usize] {
        TypeDef::Structure { size, .. } => *size,
        _ => unreachable!(),
    };

    let ty = IntType::I32;
    let push = |value| Op::PushI { value };
    let mut b = Builder::new();
    b.var(&vec![0; (data_end - DATA_START) as usize]);
    let index = b.var(&11i32.to_le_bytes());
    b.ops([push(1), push(0), Op::Div { ty }, Op::Drop, Op::Ret]);
    let inner = b.function("Inner", 4);
    b.op(Op::AddrThis { offset: 0 });
    b.op(call_fb(inner)).op(Op::Ret);
    let mixer = b.function("Mixer", size);
    b.op(Op::Addr { at: mixers + size });
    b.op(call_fb(mixer));
    let element = b.index(1, 10, 1);
    b.op(Op::Addr { at: DATA_START })
        .op(load(MemType::I32, index));
    b.op(element).op(Op::Zero { len: 1 }).op(Op::Ret);
    let program = b.build();
    verify(&program).unwrap();
    let file = |name: &str| format!("src/{name}.st");
    let lines = Lines {
        files: ["inner", "main", "mixer"].map(file).to_vec(),
        entries: vec![entry(0, 0, 4), entry(5, 2, 31), entry(8, 1, 14)],
    };

    // As it comes from a scan.
    let mut machine = Machine::new(Arc::new(program.clone()));
    let fault = machine.scan(0, &mut IoBytes::default()).unwrap_err();
    assert_eq!(
        fault.message(&program, &symbols, &lines),
        "F0002: division by zero, at src/inner.st:4 in Inner (Main.mixers[2].inner)"
    );

    for (error, pc, this, value, expected) in [
        (
            VmError::IndexOutOfBounds,
            12,
            0,
            11,
            "F0001: index 11 is outside 1..10, at src/main.st:14 in Main",
        ),
        (
            VmError::DivisionByZero,
            6,
            mixers + size,
            0,
            "F0002: division by zero, at src/mixer.st:31 in Mixer (Main.mixers[2])",
        ),
        (
            VmError::LoopStepIsZero,
            5,
            grid + 3 * size,
            0,
            "F0003: the step of a FOR is 0, at src/mixer.st:31 in Mixer (Grid[1,-1])",
        ),
        (
            VmError::TooManySteps,
            14,
            0,
            0,
            "F0004: the program took too many steps in one scan, at src/main.st:14 in Main",
        ),
        // Inside an instance but not at its start: no path is better than a wrong one.
        (
            VmError::Internal,
            7,
            mixers + 1,
            0,
            "F0005: internal error in the PLC, at src/mixer.st:31 in Mixer",
        ),
    ] {
        let fault = VmFault {
            error,
            pc,
            this,
            value,
            task: 0,
        };
        assert_eq!(fault.message(&program, &symbols, &lines), expected);
    }
    let text = fault.message(&program, &symbols, &Lines::default());
    let expected = "F0002: division by zero, at instruction 2 in Inner (Main.mixers[2].inner)";
    assert_eq!(text, expected);

    // Multi-task fault message includes `, in task <name>`, and finds block instances in a
    // second PROGRAM.
    let mut multi_symbols = symbols.clone();
    let second_mixer = data_end;
    let second_ty = plc_vm::TypeId(multi_symbols.types.len() as u32);
    let mixer_ty = symbols.find("Main.mixers[1]").unwrap().ty;
    multi_symbols.types.push(TypeDef::Structure {
        name: "Quality".to_string(),
        kind: Kind::Program,
        size: 0,
        members: vec![plc_vm::Symbol {
            name: "m".to_string(),
            ty: mixer_ty,
            place: Place::Byte(second_mixer),
            flags: Flags::NONE,
        }],
    });
    multi_symbols.roots.push(plc_vm::Symbol {
        name: "Quality".to_string(),
        ty: second_ty,
        place: Place::Byte(0),
        flags: Flags::NONE,
    });
    assert_eq!(multi_symbols.check(second_mixer + size), Ok(()));
    let mut multi_program = program.clone();
    let mut t2 = multi_program.tasks[0].clone();
    t2.name = "slow".to_string();
    t2.every = 20;
    multi_program.tasks = Box::new([multi_program.tasks[0].clone(), t2]);
    let multi_fault = VmFault {
        error: VmError::DivisionByZero,
        pc: 6,
        this: second_mixer,
        value: 0,
        task: 1,
    };
    assert_eq!(
        multi_fault.message(&multi_program, &multi_symbols, &lines),
        "F0002: division by zero, at src/mixer.st:31 in Mixer (Quality.m), in task slow"
    );
}

/// Hostile and damaged `.plcb` v8 files: wrong `numbered`, mismatched `Program::blocks`,
/// overlapping symbols with references/interfaces, hidden members with links (S1), corrupted
/// `TO_REF`/`DEREF`/`CAST` operands, and bounded `decode` memory/time on hostile v8 files.
#[test]
fn hostile_v8_files_are_refused_in_bounded_memory_and_time() {
    use plc_vm::{BlockInfo, Symbol};
    use std::time::Instant;

    // Helper: build a valid minimal v8 artifact with one numbered Block and one Interface.
    let valid_v8 = || {
        let mut n = Names::new();
        let dint = n.elementary(Elementary::Dint);
        let dev = n.add(TypeDef::Interface {
            name: "Dev".to_string(),
        });
        let blk = n.structure("Blk", Kind::Block, &[("x", dint, Flags::NONE)]);
        let blk_at = n.var("b", blk, Flags::NONE);
        let dev_at = n.var("d", dev, Flags::NONE);
        n.number(blk, &[dev]);
        let end = n.end;
        let symbols = n.build();

        let mut b = Builder::new();
        b.var(&vec![0; (end - DATA_START) as usize]);
        b.block_info(4, &[dev.0 as u16, blk.0 as u16]);
        b.op(Op::Addr { at: blk_at })
            .op(Op::AsBlock { block: 0 })
            .op(Op::ToRef)
            .op(Op::Store {
                ty: MemType::I64,
                at: dev_at,
            })
            .op(Op::Load {
                ty: MemType::I64,
                at: dev_at,
            })
            .op(Op::Cast { kind: dev.0 as u16 })
            .op(Op::Deref {
                kind: dev.0 as u16,
                len: 4,
            })
            .op(Op::Zero { len: 4 })
            .op(Op::Ret);
        let mut program = b.build();
        program.set_places(&symbols).unwrap();
        Artifact {
            alarms: Arc::default(),
            program: Arc::new(program),
            symbols: Arc::new(symbols),
            lines: Arc::new(Lines {
                files: vec!["a.st".to_string()],
                entries: vec![entry(0, 0, 1)],
            }),
            source_hash: [1; 32],
        }
    };

    let base = valid_v8();
    assert!(Artifact::decode(&base.encode()).is_ok());

    // 1. Wrong `numbered` in Symbols: out-of-range TypeId, duplicate ty, unsorted is.
    for mutate in [
        Box::new(|a: &mut Artifact| {
            Arc::make_mut(&mut a.symbols).numbered[0].ty = TypeId(999);
        }) as Box<dyn FnOnce(&mut Artifact)>,
        Box::new(|a: &mut Artifact| {
            let dup = a.symbols.numbered[0].clone();
            Arc::make_mut(&mut a.symbols).numbered.push(dup);
        }),
        Box::new(|a: &mut Artifact| {
            Arc::make_mut(&mut a.symbols).numbered[0].is.reverse();
        }),
    ] {
        let mut a = valid_v8();
        mutate(&mut a);
        let err = Artifact::decode(&a.encode()).unwrap_err();
        assert!(matches!(err, ArtifactError::Symbols(_)), "{err:?}");
    }

    // 2. Mismatched `Program::blocks` vs `Symbols::numbered`: extra block, wrong size, wrong is.
    for mutate in [
        Box::new(|a: &mut Artifact| {
            Arc::make_mut(&mut a.program).blocks = Box::new([]);
        }) as Box<dyn FnOnce(&mut Artifact)>,
        Box::new(|a: &mut Artifact| {
            Arc::make_mut(&mut a.program).blocks[0].size = 8;
        }),
        Box::new(|a: &mut Artifact| {
            let mut is = a.program.blocks[0].is.to_vec();
            is.pop();
            Arc::make_mut(&mut a.program).blocks[0].is = is.into_boxed_slice();
        }),
    ] {
        let mut a = valid_v8();
        mutate(&mut a);
        // Either verifier (AsBlock/Blocks) or set_places (Symbols) refuses it.
        assert!(Artifact::decode(&a.encode()).is_err());
    }

    // 3. Overlapping symbols with references/interfaces.
    {
        let mut a = valid_v8();
        let dev_ty = TypeId(1);
        let s = Arc::make_mut(&mut a.symbols);
        s.roots.insert(
            0,
            Symbol {
                name: "overlap".to_string(),
                ty: dev_ty,
                place: Place::Byte(DATA_START),
                flags: Flags::NONE,
            },
        );
        let err = Artifact::decode(&a.encode()).unwrap_err();
        assert!(matches!(err, ArtifactError::Symbols(_)), "{err:?}");
    }

    // 4. Hidden member with an interface (S1) in a `.plcb` v8 file.
    {
        let mut a = valid_v8();
        let dev_ty = TypeId(1);
        let s = Arc::make_mut(&mut a.symbols);
        s.roots.insert(
            0,
            Symbol {
                name: "$sneaky".to_string(),
                ty: dev_ty,
                place: Place::Byte(a.program.data_end - 8),
                flags: Flags {
                    hidden: true,
                    ..Flags::NONE
                },
            },
        );
        let err = Artifact::decode(&a.encode()).unwrap_err();
        assert!(matches!(err, ArtifactError::Symbols(_)), "{err:?}");
    }

    // 5. Corrupted TO_REF / DEREF / CAST operands or stack types.
    for bad_ops in [
        // DEREF with len = 0
        vec![
            Op::Load {
                ty: MemType::I64,
                at: DATA_START + 8,
            },
            Op::Deref { kind: 1, len: 0 },
            Op::Drop,
            Op::Ret,
        ],
        // DEREF with len > MAX_MEMORY
        vec![
            Op::Load {
                ty: MemType::I64,
                at: DATA_START + 8,
            },
            Op::Deref {
                kind: 1,
                len: plc_vm::memory::MAX_MEMORY + 1,
            },
            Op::Drop,
            Op::Ret,
        ],
        // TO_REF with Int instead of Address on stack
        vec![Op::PushI { value: 0 }, Op::ToRef, Op::Drop, Op::Ret],
        // CAST with Address instead of Int on stack
        vec![
            Op::Addr { at: DATA_START },
            Op::Cast { kind: 1 },
            Op::Drop,
            Op::Ret,
        ],
        // DEREF with Address instead of Int on stack
        vec![
            Op::Addr { at: DATA_START },
            Op::Deref { kind: 1, len: 4 },
            Op::Drop,
            Op::Ret,
        ],
    ] {
        let mut a = valid_v8();
        let p = Arc::make_mut(&mut a.program);
        let n = bad_ops.len();
        p.code = bad_ops.into_boxed_slice();
        p.marks = vec![0u8; n.div_ceil(8)].into_boxed_slice();
        p.functions[0].end = n as u32;
        let err = Artifact::decode(&a.encode()).unwrap_err();
        assert!(matches!(err, ArtifactError::Program(_)), "{err:?}");
    }

    // 6. Hostile v8 file trying to blow up `places()` / `Finder` during `Artifact::decode`
    // via deeply nested arrays of a struct with two numbered members (2^20 runs).
    {
        let mut n = Names::new();
        let b = n.elementary(Elementary::Bool);
        let mut cur = n.structure(
            "Pair",
            Kind::Structure,
            &[("a", b, Flags::NONE), ("b", b, Flags::NONE)],
        );
        for _ in 0..20 {
            cur = n.array(&[(1, 2)], cur);
        }
        n.global("bomb", cur, Flags::NONE);
        n.number(b, &[]);
        let end = n.end;
        let symbols = n.build();

        let mut builder = Builder::new();
        builder.var(&vec![0; (end - DATA_START) as usize]);
        builder.op(Op::Ret);
        let mut program = builder.build();
        program.blocks = Box::new([BlockInfo {
            size: 1,
            is: Box::new([b.0 as u16]),
            at: Box::default(),
        }]);
        let hostile = Artifact {
            alarms: Arc::default(),
            program: Arc::new(program),
            symbols: Arc::new(symbols),
            lines: Arc::new(Lines {
                files: vec!["a.st".to_string()],
                entries: vec![entry(0, 0, 1)],
            }),
            source_hash: [2; 32],
        };
        let bytes = hostile.encode();
        let start = Instant::now();
        let mut decoded = None;
        let used = measure(|| decoded = Some(Artifact::decode(&bytes)));
        assert!(
            matches!(decoded.unwrap(), Err(ArtifactError::Symbols(_))),
            "expected too many places error"
        );
        assert!(
            used.bytes_max < 128 * 1024 * 1024,
            "hostile v8 decode used {} bytes",
            used.bytes_max
        );
        assert!(
            start.elapsed().as_secs() < 5,
            "hostile v8 decode took {:?}",
            start.elapsed()
        );
    }
}
