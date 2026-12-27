//! `VmPlcProgram` replaces its program between two scans and keeps the variables.
//! The tests of the language and the VM are in `plc-lang` and `plc-vm`.

use plc_core::{PlcProgram, ProcessImage, ScanContext};
use plc_rt::triple_buffer;
use plc_runtime::vm_runner::VmPlcProgram;
use plc_vm::{Artifact, Value};

fn make_ctx(cycle: u64, period_ns: u64) -> ScanContext {
    ScanContext {
        cycle,
        period_ns,
        monotonic_ns: cycle * period_ns,
        dt_secs: period_ns as f64 / 1_000_000_000.0,
        overrun: false,
    }
}

fn cycles(vm: &VmPlcProgram, artifact: &Artifact) -> Option<Value> {
    let symbol = artifact.find("Cycles")?;
    vm.state.read(symbol.ty, symbol.index)
}

#[test]
fn hot_reload_keeps_the_variables() {
    let v1 = plc_lang::compile(
        "VAR Cycles : INT; END_VAR
        Cycles := Cycles + 1;",
    )
    .expect("v1 must compile");
    let v2 = plc_lang::compile(
        "VAR Cycles : INT; END_VAR
        Cycles := Cycles + 1;
        %QX0.3 := TRUE;",
    )
    .expect("v2 must compile");
    assert!(v1.same_layout(&v2));

    let (mut tx, rx) = triple_buffer(v1.program);
    let mut vm = VmPlcProgram::new(v1.program, Some(rx));
    let mut io = ProcessImage::<8, 8, 8, 8, 2>::new();
    for c in 0..10 {
        vm.step(&make_ctx(c, 1_000_000), &mut io);
    }
    assert_eq!(cycles(&vm, &v1), Some(Value::Int(10)));
    assert!(!io.dq.get(0, 3));

    tx.publish(v2.program);
    vm.step(&make_ctx(10, 1_000_000), &mut io);
    assert_eq!(vm.active_program().crc32, v2.program.crc32);
    assert_eq!(cycles(&vm, &v2), Some(Value::Int(11)));
    assert!(io.dq.get(0, 3), "new logic must run on the next scan");
    assert_eq!(vm.last_error, None);
}
