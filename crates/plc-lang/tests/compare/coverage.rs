//! What the random programs must have done, so that a comparison without a difference means
//! something. The lists follow from the tables of the language, not from what the generator
//! happens to make.

use plc_lang::stdlib::{conversion_exists, Allowed, Function, Side, FUNCTIONS};
use plc_lang::types::{as_real, converts, is_bits, is_integer, is_number, is_real};
use plc_vm::op::OPS;
use plc_vm::{Block, Elementary};

use crate::Seen;

/// Fewer times than this is as good as never.
const LEAST: u64 = 5;

fn wanted() -> Vec<String> {
    let mut all: Vec<String> = [
        "statement assign",
        "statement call",
        "statement evaluate",
        "statement if",
        "statement elsif",
        "statement else",
        "statement case",
        "statement case else",
        "statement for",
        "statement while",
        "statement repeat",
        "statement exit",
        "statement continue",
        "statement return",
        "for at the end of its type",
        "case enumeration",
        "call of a FUNCTION",
        "call of a FUNCTION_BLOCK",
        "the right side is left out",
        "call of SUPER()",
        "call of a body that the instance decides",
        "a call of a known version",
        "a call of a version that the instance decides",
        "another version than the declared one",
        "a method",
        "GET",
        "SET",
        "read THIS",
        "write THIS",
        "a constant of a block",
        "a standard function with another order",
        "a call in an index behind =>",
        "a call in an index of a target INT",
        "a call in an index of a target STRING",
        "a call in an index of a target structure",
        "index constant",
        "index variable",
        "read bit",
        "write bit",
        "F0001",
        "F0002",
        "F0003",
        "F0006",
        "NULL",
        "interface link",
        "interface cast",
        "interface cast succeeded",
        "interface cast gave NULL",
        "call through an interface",
        "Equal of interface",
        "NotEqual of interface",
        "Time",
        "enumeration_TO_INT",
        "convert STRING to STRING",
        "Multiply of TIME",
        "Divide of TIME",
        "TimeTimesReal of TIME",
        "TimeByReal of TIME",
        "RealTimesTime of LREAL",
    ]
    .map(str::to_string)
    .to_vec();
    let mut add = |what: String| all.push(what);
    for block in Block::ALL {
        add(format!("block {}", block.name()));
    }
    for needs_ack in [true, false] {
        add(format!("an alarm with NeedsAck {needs_ack}"));
    }
    for place in [
        "a global variable",
        "Var of a Program",
        "Temp of a Program",
        "Var of a FunctionBlock",
        "Temp of a FunctionBlock",
        "Output of a FunctionBlock",
        "InOut of a FunctionBlock",
        "Var of a Function",
        "Temp of a Function",
        "Output of a Function",
        "InOut of a Function",
        "Result of a Function",
    ] {
        add(format!("read {place}"));
        add(format!("write {place}"));
    }
    for size in ["Bit", "Byte", "Word", "Double"] {
        add(format!("read an address Input {size}"));
        add(format!("read an address Output {size}"));
        add(format!("write an address Output {size}"));
    }
    add("read Input of a FunctionBlock".to_string());
    add("read Input of a Function".to_string());

    let others = ["STRING", "enumeration", "structure", "array", "interface"];
    let elementary = Elementary::ALL.iter().map(|ty| ty.name());
    for ty in elementary.chain(others) {
        for way in ["read type", "write type", "input", "output", "in_out"] {
            add(format!("{way} {ty}"));
        }
    }
    let compare = [
        "Equal",
        "NotEqual",
        "Less",
        "LessEqual",
        "Greater",
        "GreaterEqual",
    ];
    for ty in Elementary::ALL {
        let name = ty.name();
        let is_time = *ty == Elementary::Time;
        let count = if *ty == Elementary::Bool {
            2
        } else {
            compare.len()
        };
        for op in &compare[..count] {
            add(format!("{op} of {name}"));
        }
        let ops: &[&str] = match ty {
            _ if is_integer(*ty) => &["Add", "Subtract", "Multiply", "Divide", "Mod"],
            _ if is_real(*ty) => &["Add", "Subtract", "Multiply", "Divide", "Power"],
            _ if is_time => &["Add", "Subtract"],
            _ => &["And", "Or", "Xor"],
        };
        for op in ops {
            add(format!("{op} of {name}"));
        }
        if is_real(*ty) || is_time || converts(Elementary::Sint, *ty) || *ty == Elementary::Sint {
            add(format!("negate {name}"));
        }
        if is_bits(*ty) || *ty == Elementary::Bool {
            add(format!("not {name}"));
        }
        if is_bits(*ty) || is_integer(*ty) {
            add(format!("case {name}"));
        }
        if is_integer(*ty) {
            add(format!("for {name}"));
        }
        for to in Elementary::ALL {
            if converts(*ty, *to) {
                add(format!("convert {name} to {}", to.name()));
            }
        }
        for function in FUNCTIONS {
            let fits = match function.allowed {
                Allowed::Nothing => false,
                Allowed::Numbers => is_number(*ty),
                Allowed::NumbersAndTime => is_number(*ty) || is_time,
                // An integer has become a real.
                Allowed::AsReal | Allowed::OnlyReal => as_real(*ty) == Some(*ty),
                Allowed::OnlyBits => is_bits(*ty),
                Allowed::Single => true,
            };
            if fits {
                add(format!("{:?} of {name}", function.function));
            }
        }
    }
    for ty in ["STRING", "enumeration"] {
        for function in [Function::Sel, Function::Mux, Function::Move] {
            add(format!("{function:?} of {ty}"));
        }
        let count = if ty == "STRING" { compare.len() } else { 2 };
        for op in &compare[..count] {
            add(format!("{op} of {ty}"));
        }
    }
    for function in FUNCTIONS.iter().filter(|f| f.allowed == Allowed::Nothing) {
        add(format!("{:?}", function.function));
    }
    let sides = Elementary::ALL.iter().map(|ty| Side::Elementary(*ty));
    let sides: Vec<_> = sides.chain([Side::Text]).collect();
    for from in &sides {
        for to in sides.iter().filter(|to| conversion_exists(*from, **to)) {
            add(format!("{}_TO_{}", from.name(), to.name()));
        }
    }
    all
}

pub fn check(seen: &Seen) {
    println!(
        "{} scans of one statement, {} scans, {} programs too long",
        seen.statements, seen.scans, seen.too_long
    );
    let count = |what: &String| seen.done.get(what).copied().unwrap_or(0);
    let missing: Vec<_> = wanted()
        .into_iter()
        .filter(|what| count(what) < LEAST)
        .collect();
    assert!(missing.is_empty(), "seldom or never done: {missing:#?}");
    // Every instruction that the compiler emits is in some program.
    let missing: Vec<_> = OPS
        .iter()
        .filter(|op| !seen.ops.contains(op.name))
        .map(|op| op.name)
        .collect();
    assert!(
        missing.is_empty(),
        "instructions that never occur: {missing:?}"
    );
    assert!(
        seen.too_long * 100 < seen.scans,
        "too many programs that take too long"
    );
}
