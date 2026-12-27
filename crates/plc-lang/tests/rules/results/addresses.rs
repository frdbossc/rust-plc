//! Chapter 10.

use plc_vm::v2::memory::{ANALOG_INPUTS, ANALOG_OUTPUTS, ENCODERS};

use crate::run::*;

// R-10.1.2, R-10.2.2
#[test]
fn numbers_count_bytes() {
    let mut plc = Plc::main(
        "w, w1 : WORD; d : DWORD; b : BYTE;",
        "w := %IW2; w1 := %IW1; d := %ID2; b := %IB3;",
    );
    plc.io.inputs[..8].copy_from_slice(&[0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87]);
    plc.scan();
    let all = ["Main.w", "Main.w1", "Main.d", "Main.b"];
    let expected = format!("{} {} {} {}", 0x4332, 0x3221, 0x6554_4332_u32, 0x43);
    assert_eq!(plc.show_all(&all), expected);
    let mut plc = Plc::main("w : WORD;", "%QB0 := 16#34; %QB1 := 16#12; w := %QW0;");
    plc.scan();
    assert_eq!(plc.show("Main.w"), 0x1234.to_string());
}

// R-10.2.3
#[test]
fn bits_of_a_word() {
    for bit in 0..16 {
        let statements = format!(
            "%QX{}.{} := TRUE; o.{bit} := NOT o.{bit}; x := o = 0; o.{bit} := TRUE;",
            2 + bit / 8,
            bit % 8
        );
        let mut plc = Plc::main("o AT %QW2 : WORD; x : BOOL;", &statements);
        plc.scan();
        assert_eq!(
            plc.show_all(&["Main.x", "Main.o"]),
            format!("TRUE {}", 1 << bit)
        );
        assert_eq!(plc.io.outputs[2 + bit / 8], 1 << (bit % 8));
    }
}

// R-10.3.4, R-10.3.5
#[test]
fn addresses_that_overlap() {
    let mut plc = Plc::main(
        "a, b : BOOL; w : WORD;",
        "%QB0 := 16#01; a := %QX0.0; %QX0.7 := TRUE; %QX1.0 := TRUE; %QX0.0 := FALSE; w := %QW0;",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.a", "Main.w"]),
        format!("TRUE {}", 0x0180)
    );
    assert_eq!(plc.io.outputs[..2], [0x80, 0x01]);
}

#[test]
fn outputs_keep_what_the_program_wrote() {
    let mut plc = Plc::main(
        "n : INT; x : BYTE;",
        "x := %QB0; n := n + 1; IF n = 1 THEN %QB0 := 5; END_IF;",
    );
    plc.scan().scan();
    assert_eq!(
        (plc.show("Main.x"), plc.io.outputs[0]),
        ("5".to_string(), 5)
    );
}

// R-10.4.2
#[test]
fn the_places_of_the_channels() {
    for n in 0..8 {
        assert_eq!(ANALOG_INPUTS.byte(n), Some(64 + 2 * n));
        assert_eq!(ANALOG_OUTPUTS.byte(n), Some(64 + 2 * n));
        let encoder = (n < 4).then_some(80 + 4 * n);
        assert_eq!(ENCODERS.byte(n), encoder);
    }
    let mut plc = Plc::main(
        "Raw AT %IW68 : INT; Valve AT %QW64 : INT; Position AT %ID80 : DINT; all : DWORD;",
        "Valve := Raw + 1; all := %ID80;",
    );
    plc.io.inputs[68..70].copy_from_slice(&(-5i16).to_le_bytes());
    plc.io.inputs[80..84].copy_from_slice(&(-7i32).to_le_bytes());
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.Position", "Main.all"]),
        "-7 4294967289"
    );
    assert_eq!(plc.io.outputs[64..66], (-4i16).to_le_bytes());
}

#[test]
fn only_outputs_that_the_program_writes_are_marked() {
    let text = "FUNCTION F VAR_IN_OUT w : INT; END_VAR END_FUNCTION
        FUNCTION G VAR_OUTPUT q : BOOL; END_VAR END_FUNCTION
        PROGRAM Main VAR a AT %QX1.3 : BOOL; r AT %QX1.4 : BOOL; w AT %QW66 : INT; x : BOOL; n : INT; END_VAR
            %QX0.2 := r; a := TRUE; F(w); G(q => %QX2.0); x := %QX3.0; RETURN; %QB4 := 1; END_PROGRAM";
    let mut plc = Plc::new(text);
    let written = plc.artifact.program.written;
    let bits: Vec<_> = written
        .iter()
        .enumerate()
        .filter(|(_, bits)| **bits != 0)
        .map(|(at, bits)| (at, *bits))
        .collect();
    assert_eq!(bits, [(0, 4), (1, 8), (2, 1), (66, 0xFF), (67, 0xFF)]);
    // The others are off.
    plc.io.outputs[..5].fill(0xFF);
    plc.scan();
    assert_eq!(plc.io.outputs[..5], [0, 8, 0, 0, 0]);
}
