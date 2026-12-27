//! The `.plcb` format: round trips, and refusing everything that is not valid.

mod common;

use common::Rng;
use plc_vm::{
    source_hash, Artifact, ArtifactError, Op, Symbol, VarType, VmError, VmProgram, FORMAT_VERSION,
};

/// Where the parts of the file start.
const VERSION_AT: usize = 4;
const STEPS_AT: usize = 38;
const OPS_AT: usize = 42;

fn symbol(name: &str, ty: VarType, index: u8) -> Symbol {
    Symbol {
        name: name.to_string(),
        ty,
        index,
        retain: false,
    }
}

fn artifact(ops: &[Op], symbols: Vec<Symbol>) -> Artifact {
    Artifact::new(common::program(ops), symbols, source_hash(b"text"))
}

fn random_artifact(rng: &mut Rng) -> Artifact {
    let mut symbols = Vec::new();
    for ty in [VarType::Bool, VarType::Int, VarType::Real] {
        for index in 0..rng.below(5) as u8 {
            let mut symbol = symbol(&format!("_v{}", symbols.len()), ty, index);
            symbol.retain = rng.chance(50);
            symbols.push(symbol);
        }
    }
    Artifact::new(rng.valid_program(), symbols, source_hash(b"text"))
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            }
        })
    })
}

/// Corrects the checksum at the end, so that `decode` looks at the content.
fn seal(bytes: &mut [u8]) {
    if let Some((body, crc)) = bytes.split_last_chunk_mut::<4>() {
        *crc = crc32(body).to_le_bytes();
    }
}

#[test]
fn source_hash_is_sha_256() {
    let hex: String = source_hash(b"abc")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(
        hex,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn the_file_layout_is_fixed() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);

    let mut retained = symbol("ab", VarType::Real, 3);
    retained.retain = true;
    let mut program = VmProgram::empty();
    program.push(Op::PushInt(-2)).unwrap();
    let artifact = Artifact::new(program, vec![retained], [7; 32]);

    let mut expected = b"PLCB\x01\x00".to_vec();
    expected.extend([7; 32]);
    expected.extend([0, 8, 0, 0]); // 2048 steps
    expected.extend([1, 0, 0, 0, 2, 0xFE, 0xFF, 0xFF, 0xFF]);
    expected.extend([1, 0, 0, 0, 2, 3, 1, 2, 0, 0, 0, b'a', b'b']);
    let crc = crc32(&expected);
    expected.extend(crc.to_le_bytes());

    assert_eq!(artifact.encode(), expected);
    assert_eq!(artifact.program.crc32, crc);
    assert_eq!(Artifact::decode(&expected), Ok(artifact));
}

#[test]
fn round_trip() {
    let mut rng = Rng(4);
    for _ in 0..2_000 {
        let artifact = random_artifact(&mut rng);
        let bytes = artifact.encode();
        let decoded = Artifact::decode(&bytes).unwrap();
        // Compares the bytes, because a program may contain NaN.
        assert_eq!(decoded.encode(), bytes);
        assert_eq!(decoded.symbols, artifact.symbols);
        assert_eq!(decoded.source_hash, artifact.source_hash);
        assert_eq!(decoded.program.crc32, artifact.program.crc32);
        assert_eq!(decoded.program.len, artifact.program.len);
    }
}

#[test]
fn refuses_damaged_files() {
    let good = artifact(
        &[Op::PushInt(1), Op::StoreInt(0)],
        vec![symbol("a", VarType::Int, 0)],
    )
    .encode();
    assert!(Artifact::decode(&good).is_ok());

    for len in 0..good.len() {
        assert!(Artifact::decode(&good[..len]).is_err(), "{len}");
    }
    for bit in 0..good.len() * 8 {
        let mut bytes = good.clone();
        bytes[bit / 8] ^= 1 << (bit % 8);
        assert!(Artifact::decode(&bytes).is_err(), "{bit}");
    }

    let mut bytes = good.clone();
    bytes[0] = b'X';
    assert_eq!(Artifact::decode(&bytes), Err(ArtifactError::NotAnArtifact));

    let mut bytes = good.clone();
    bytes[VERSION_AT] = 9;
    seal(&mut bytes);
    assert_ne!(FORMAT_VERSION, 9);
    assert_eq!(
        Artifact::decode(&bytes),
        Err(ArtifactError::UnsupportedVersion(9))
    );

    let mut bytes = good.clone();
    bytes[STEPS_AT] ^= 1;
    assert_eq!(Artifact::decode(&bytes), Err(ArtifactError::BadChecksum));

    let mut bytes = good.clone();
    bytes.push(0);
    seal(&mut bytes);
    assert_eq!(Artifact::decode(&bytes), Err(ArtifactError::TrailingBytes));

    let mut bytes = good.clone();
    bytes[OPS_AT..OPS_AT + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    seal(&mut bytes);
    assert_eq!(
        Artifact::decode(&bytes),
        Err(ArtifactError::TooManyOps(u32::MAX))
    );

    let mut bytes = good;
    bytes[OPS_AT + 4] = 200;
    seal(&mut bytes);
    assert_eq!(Artifact::decode(&bytes), Err(ArtifactError::BadOp(0)));
}

#[test]
fn refuses_bytecode_that_does_not_verify() {
    let bytes = artifact(&[Op::PushInt(1), Op::LoadAi { ch: 9 }], vec![]).encode();
    let Err(ArtifactError::Program(fault)) = Artifact::decode(&bytes) else {
        panic!("must be refused");
    };
    assert_eq!((fault.error, fault.pc), (VmError::InvalidAddress, 1));
}

#[test]
fn refuses_bad_symbols() {
    let int = VarType::Int;
    for (bad, symbols) in [
        (0, vec![symbol("a", int, 64)]),
        (0, vec![symbol("a", VarType::Real, 32)]),
        (0, vec![symbol("", int, 0)]),
        (0, vec![symbol("1a", int, 0)]),
        (0, vec![symbol("a b", int, 0)]),
        (0, vec![symbol("é", int, 0)]),
        (0, vec![symbol(&"a".repeat(129), int, 0)]),
        (1, vec![symbol("a", int, 0), symbol("A", int, 1)]),
        (1, vec![symbol("a", int, 0), symbol("b", int, 0)]),
    ] {
        let bytes = artifact(&[], symbols.clone()).encode();
        assert_eq!(
            Artifact::decode(&bytes),
            Err(ArtifactError::BadSymbol(bad)),
            "{symbols:?}"
        );
    }
    let many = (0..161).map(|i| symbol(&format!("v{i}"), int, 0)).collect();
    assert_eq!(
        Artifact::decode(&artifact(&[], many).encode()),
        Err(ArtifactError::TooManySymbols(161))
    );
}

#[test]
fn random_and_mutated_bytes_never_panic() {
    let mut rng = Rng(5);
    let mut accepted = 0;
    let mut check = |bytes: &[u8]| {
        if let Ok(artifact) = Artifact::decode(bytes) {
            assert_eq!(artifact.program.verify(), Ok(()));
            // Each valid artifact has exactly one encoding.
            assert_eq!(artifact.encode(), bytes);
            accepted += 1;
        }
    };

    for _ in 0..20_000 {
        let mut bytes: Vec<u8> = (0..rng.below(200)).map(|_| rng.next() as u8).collect();
        check(&bytes);
        if bytes.len() > OPS_AT + 4 {
            // Random content behind a valid header.
            bytes[..6].copy_from_slice(b"PLCB\x01\x00");
            bytes[STEPS_AT..OPS_AT].copy_from_slice(&500u32.to_le_bytes());
            let ops = rng.below(6) as u32;
            bytes[OPS_AT..OPS_AT + 4].copy_from_slice(&ops.to_le_bytes());
            seal(&mut bytes);
            check(&bytes);
        }
    }
    for _ in 0..500 {
        let good = random_artifact(&mut rng).encode();
        for _ in 0..40 {
            let mut bytes = good.clone();
            for _ in 0..1 + rng.below(3) {
                let at = rng.below(bytes.len());
                match rng.below(4) {
                    0 => bytes[at] = rng.next() as u8,
                    1 => bytes[at] ^= 1 << rng.below(8),
                    2 => bytes.truncate(at.max(1)),
                    _ => bytes.insert(at, rng.next() as u8),
                }
            }
            check(&bytes);
            seal(&mut bytes);
            check(&bytes);
        }
    }
    assert!(accepted > 1_000, "{accepted}");
}

#[test]
fn find_ignores_case() {
    let artifact = artifact(
        &[],
        vec![symbol("a", VarType::Int, 0), symbol("Bc", VarType::Int, 1)],
    );
    assert_eq!(artifact.find("bC").map(|s| s.index), Some(1));
    assert_eq!(artifact.find("c"), None);
}

#[test]
fn same_layout_compares_everything_about_the_variables() {
    let base = || vec![symbol("a", VarType::Int, 0), symbol("b", VarType::Int, 1)];
    let a = artifact(&[], base());
    assert!(a.same_layout(&artifact(&[Op::Halt], base())));

    let mut other_case = base();
    other_case[0].name = "A".into();
    assert!(a.same_layout(&artifact(&[], other_case)));

    let mut changes = vec![base(); 6];
    changes[0][0].name = "c".into();
    changes[1][0].ty = VarType::Real;
    changes[2][0].index = 2;
    changes[3].swap(0, 1);
    changes[4][0].retain = true;
    changes[5].pop();
    for symbols in changes {
        let b = artifact(&[], symbols);
        assert!(!a.same_layout(&b), "{:?}", b.symbols);
        assert!(!b.same_layout(&a), "{:?}", b.symbols);
    }
}
