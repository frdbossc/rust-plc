//! References and interfaces in the scenarios of a project: a path, or `""` for `NULL`.

#[path = "../../plc-vm/tests/vm/builder.rs"]
#[allow(dead_code)]
mod builder;
#[path = "../../plc-vm/tests/vm/names.rs"]
#[allow(dead_code)]
mod names;

use std::sync::Arc;

use builder::Builder;
use names::{Names, NONE};
use plc_testing::runner::run;
use plc_testing::scenario::parse;
use plc_vm::memory::DATA_START;
use plc_vm::{Artifact, Elementary, Kind, LineEntry, Lines, MemType, Op, TypeDef};

/// `Main.List[2]` points to `Main.Pumps[1]`, `Main.List[1]` to nothing, `Main.Ref` to
/// `Main.Pumps[2].Speed`, and `Main.NullRef` to nothing.
fn project() -> Artifact {
    let mut n = Names::new();
    let int = n.elementary(Elementary::Int);
    let to_int = n.add(TypeDef::Reference { to: int });
    let device = n.add(TypeDef::Interface {
        name: "Device".to_string(),
    });
    let pump = n.structure("Pump", Kind::Block, &[("Speed", int, NONE)]);
    let pumps = n.array(&[(1, 2)], pump);
    let list = n.array(&[(1, 2)], device);
    let first = n.var("Pumps", pumps, NONE);
    let links = n.var("List", list, NONE);
    let r = n.var("Ref", to_int, NONE);
    let _null_r = n.var("NullRef", to_int, NONE);
    n.number(pump, &[device]);
    n.number(int, &[]);
    let size = n.end - DATA_START;
    let symbols = n.build();
    let mut b = Builder::new();
    b.var(&vec![0; size as usize]);
    b.block_info(2, &[device.0 as u16, pump.0 as u16]);
    b.block_info(2, &[int.0 as u16]);
    b.op(Op::Addr { at: first });
    b.op(Op::AsBlock { block: 0 }).op(Op::ToRef);
    b.op(Op::Store {
        ty: MemType::I64,
        at: links + 8,
    });
    b.op(Op::Addr { at: first + 2 });
    b.op(Op::AsBlock { block: 1 }).op(Op::ToRef);
    b.op(Op::Store {
        ty: MemType::I64,
        at: r,
    });
    b.op(Op::Ret);
    let artifact = Artifact {
        program: Arc::new(b.build()),
        symbols: Arc::new(symbols),
        lines: Arc::new(Lines {
            files: vec!["src/a.st".to_string()],
            entries: vec![LineEntry {
                pc: 0,
                file: 0,
                line: 1,
            }],
        }),
        alarms: Arc::default(),
        source_hash: [0; 32],
    };
    Artifact::decode(&artifact.encode()).unwrap()
}

fn text(step: &str) -> String {
    format!("name = \"links\"\n\n[[step]]\nrun_ms = 1\n{step}\n")
}

// R-19.3.2
#[test]
fn a_scenario_compares_the_path() {
    let artifact = project();
    let result = |expect: &str| {
        let step = text(&format!("expect = {{ {expect} }}"));
        let scenario = parse("tests/links.toml", &step, &artifact).unwrap();
        run(&scenario, &artifact, 1_000)
    };
    // Names of variables don't know upper and lower case.
    for right in [
        "\"Main.List[2]\" = \"Main.Pumps[1]\", \"Main.List[1]\" = \"\"",
        "\"Main.List[2]\" = \"main.PUMPS[1]\"",
        "\"Main.Ref\" = \"Main.Pumps[2].Speed\", \"Main.NullRef\" = \"\"",
        "\"Main.Ref\" = \"main.pumps[2].speed\"",
    ] {
        let result = result(right);
        assert!(result.failures.is_empty(), "{right}: {result:?}");
    }
    for wrong in [
        "\"Main.List[2]\" = \"Main.Pumps[2]\"",
        "\"Main.List[2]\" = \"\"",
        "\"Main.List[1]\" = \"Main.Pumps[1]\"",
        "\"Main.Ref\" = \"Main.Pumps[1].Speed\"",
        "\"Main.Ref\" = \"\"",
        "\"Main.NullRef\" = \"Main.Pumps[2].Speed\"",
    ] {
        let result = result(wrong);
        assert_eq!(result.failures.len(), 1, "{wrong}: {result:?}");
    }
}

// R-19.3.1
#[test]
fn a_scenario_sets_none_and_expects_nothing_else() {
    let artifact = project();
    for (step, expected) in [
        (
            "set = { \"Main.List[1]\" = \"Main.Pumps[1]\" }",
            "set takes inputs only",
        ),
        (
            "set = { \"Main.Ref\" = \"Main.Pumps[1].Speed\" }",
            "set takes inputs only",
        ),
        ("set = { \"Main.Ref\" = \"\" }", "set takes inputs only"),
        (
            "expect = { \"Main.List[1]\" = 0 }",
            "takes the path of a variable",
        ),
        (
            "expect = { \"Main.Ref\" = 0 }",
            "takes the path of a variable",
        ),
        ("expect = { \"Main.List[1]\" = \"Main.Pump\" }", "Main.Pump"),
        ("expect = { \"Main.List\" = \"\" }", "Main.List"),
    ] {
        let problems = parse("tests/links.toml", &text(step), &artifact).unwrap_err();
        let found = problems.iter().any(|p| format!("{p:?}").contains(expected));
        assert!(found, "{step}: {problems:?}");
    }
}
