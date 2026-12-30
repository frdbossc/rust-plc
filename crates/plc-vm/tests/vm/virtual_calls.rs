//! Runtime tests for `AS_BLOCK`, `CALL_V`, tagged addresses, `F0006`, `F0007`, and `F0005` on
//! made-up files.

use std::sync::Arc;

use allocation_counter::measure;
use plc_vm::memory::{DATA_START, DEFAULT_SCAN_US, MAX_DYNAMIC_CALLS, OUTPUT_BYTES};
use plc_vm::{
    verify, Block, Cmp, IntType, IoBytes, Machine, MemType, Op, Program, TaskInfo, VmError,
    VmFault, NO_FUNCTION,
};

use crate::builder::{call, call_fb, load, store, Builder, WINDOW};

const DINT: MemType = MemType::I32;

fn start(program: Program) -> Machine {
    if let Err(e) = verify(&program) {
        panic!("{e}\n{program}");
    }
    Machine::new(Arc::new(program))
}

fn scan(machine: &mut Machine) -> Result<(), VmFault> {
    machine.scan(1_000_000, &mut IoBytes::default())
}

fn dint(machine: &Machine, at: u32) -> i32 {
    i32::from_le_bytes(
        machine.data()[at as usize..at as usize + 4]
            .try_into()
            .unwrap(),
    )
}

#[test]
fn polymorphic_dispatch_across_base_and_derived() {
    let mut b = Builder::new();
    let base_inst = b.var(&[0; 16]);
    let derived_inst = b.var(&[0; 24]);

    // Base.Step: writes 10 at this+0.
    b.op(Op::PushI { value: 10 })
        .op(Op::StoreThis {
            ty: DINT,
            offset: 0,
        })
        .op(Op::Ret);
    let base_step = b.function("Base_Step", 16);

    // Derived.Step: writes 20 at this+0 and 99 at this+16.
    b.op(Op::PushI { value: 20 })
        .op(Op::StoreThis {
            ty: DINT,
            offset: 0,
        })
        .op(Op::PushI { value: 99 })
        .op(Op::StoreThis {
            ty: DINT,
            offset: 16,
        })
        .op(Op::Ret);
    let derived_step = b.function("Derived_Step", 24);

    let base_blk = b.block_info(16, &[0]);
    let derived_blk = b.block_info(24, &[0, 1]);
    let fam_step = b.family(&[], 0, &[base_step, derived_step]);

    // Main calls Step virtually on both Base and Derived instances.
    b.op(Op::Addr { at: base_inst })
        .op(Op::AsBlock { block: base_blk })
        .op(Op::CallV {
            family: fam_step,
            by: 0,
        })
        .op(Op::Addr { at: derived_inst })
        .op(Op::AsBlock { block: derived_blk })
        .op(Op::CallV {
            family: fam_step,
            by: 0,
        })
        .op(Op::Ret);

    let mut machine = start(b.build());
    scan(&mut machine).unwrap();
    assert_eq!(dint(&machine, base_inst), 10);
    assert_eq!(dint(&machine, derived_inst), 20);
    assert_eq!(dint(&machine, derived_inst + 16), 99);
}

#[test]
fn addr_this_zero_and_call_fb_preserve_tag_while_member_offsets_clear_it() {
    let mut b = Builder::new();
    let derived_inst = b.var(&[0; 24]);

    // Family 0: Compute -> writes 100 (Base) or 200 (Derived) into this+0.
    b.op(Op::PushI { value: 100 })
        .op(Op::StoreThis {
            ty: DINT,
            offset: 0,
        })
        .op(Op::Ret);
    let base_compute = b.function("Base_Compute", 16);

    b.op(Op::PushI { value: 200 })
        .op(Op::StoreThis {
            ty: DINT,
            offset: 0,
        })
        .op(Op::Ret);
    let derived_compute = b.function("Derived_Compute", 24);

    let base_blk = b.block_info(16, &[0]);
    let derived_blk = b.block_info(24, &[0, 1]);
    let fam_compute = b.family(&[], 0, &[base_compute, derived_compute]);

    // Base.Run: calls THIS.Compute() via ADDR_THIS 0 + CALL_V.
    b.op(Op::AddrThis { offset: 0 })
        .op(Op::CallV {
            family: fam_compute,
            by: 0,
        })
        .op(Op::Ret);
    let base_run = b.function("Base_Run", 16);

    // Main calls Base.Run via CALL_FB on a tagged Derived instance -> CALL_FB preserves tag,
    // ADDR_THIS 0 preserves tag -> dispatches to Derived_Compute (200)!
    b.op(Op::Addr { at: derived_inst })
        .op(Op::AsBlock { block: derived_blk })
        .op(call_fb(base_run))
        .op(Op::Ret);
    let _ = base_blk;

    let mut machine = start(b.build());
    scan(&mut machine).unwrap();
    assert_eq!(dint(&machine, derived_inst), 200);

    // Verify ADDR_THIS(offset > 0), OFFSET, and INDEX clear the upper 32-bit block tag.
    // Family 0 has first = 1 (so block tag 0 has no entry -> F0005 if tag was cleared).
    for mode in 0..3 {
        let mut b = Builder::new();
        let arr = b.var(&[0; 48]);
        b.op(Op::Ret);
        let dummy = b.function("Dummy", 16);
        let _blk0 = b.block_info(16, &[0]);
        let blk1 = b.block_info(24, &[0, 1]);
        let fam = b.family(&[], 1, &[dummy]);

        match mode {
            0 => {
                // Inside block, ADDR_THIS(4) clears tag -> CALL_V sees block_id = 0 < first(1) -> F0005.
                b.op(Op::AddrThis { offset: 4 })
                    .op(Op::CallV { family: fam, by: 0 })
                    .op(Op::Ret);
                let holder = b.function("Holder", 24);
                b.op(Op::Addr { at: arr })
                    .op(Op::AsBlock { block: blk1 })
                    .op(call_fb(holder))
                    .op(Op::Ret);
            }
            1 => {
                // OFFSET clears tag even with offset = 0.
                b.op(Op::Addr { at: arr })
                    .op(Op::AsBlock { block: blk1 })
                    .op(Op::Offset { offset: 0 })
                    .op(Op::CallV { family: fam, by: 0 })
                    .op(Op::Ret);
            }
            _ => {
                // INDEX clears tag.
                let idx = b.index(0, 2, 24);
                b.op(Op::Addr { at: arr })
                    .op(Op::AsBlock { block: blk1 })
                    .op(Op::PushI { value: 0 })
                    .op(idx)
                    .op(Op::CallV { family: fam, by: 0 })
                    .op(Op::Ret);
            }
        }
        let mut machine = start(b.build());
        let fault = scan(&mut machine).unwrap_err();
        assert_eq!(fault.error, VmError::Internal, "mode {mode}");
    }
}

#[test]
fn tagged_addresses_work_with_all_memory_and_block_instructions() {
    let mut b = Builder::new();
    let src = b.var(&[0; 48]);
    let dst = b.var(&[0; 48]);
    let text_a = b.text(20, "hello");
    let text_len_out = b.var(&[0; 4]);
    let blk_mem = b.block_info(32, &[0]);
    let blk_text = b.block_info(21, &[1]);

    // StoreAt / LoadAt / Copy / Zero / StrLen / RunBlock(Ton) on tagged addresses.
    b.op(Op::PushI { value: 1234 })
        .op(Op::Addr { at: src })
        .op(Op::AsBlock { block: blk_mem })
        .op(Op::StoreAt { ty: DINT });
    b.op(Op::Addr { at: src })
        .op(Op::AsBlock { block: blk_mem })
        .op(Op::Addr { at: dst })
        .op(Op::AsBlock { block: blk_mem })
        .op(Op::Copy { len: 4 });
    b.op(Op::Addr { at: src })
        .op(Op::AsBlock { block: blk_mem })
        .op(Op::Zero { len: 4 });
    b.op(Op::Addr { at: text_a })
        .op(Op::AsBlock { block: blk_text })
        .op(Op::StrLen { src: 20 })
        .op(store(DINT, text_len_out));
    // Run TON on a tagged address (32 bytes).
    b.op(Op::Addr { at: src })
        .op(Op::AsBlock { block: blk_mem })
        .op(Op::RunBlock { block: Block::Ton });
    b.op(Op::Ret);

    let mut machine = start(b.build());
    scan(&mut machine).unwrap();
    assert_eq!(dint(&machine, src), 0);
    assert_eq!(dint(&machine, dst), 1234);
    assert_eq!(dint(&machine, text_len_out), 5);
}

#[test]
fn var_in_out_preserves_block_tag_and_mutates_in_out_in_call_v() {
    let mut b = Builder::new();
    let derived_inst = b.var(&7i32.to_le_bytes());
    b.var(&[0; 24]); // padding so derived_inst has >= 24 bytes
    let out_var = b.var(&[0; 4]);

    // Base.AddTo(VAR_IN_OUT acc : DINT): acc := acc + this.val (1x).
    let acc0 = b.reference(4);
    b.op(Op::RefGet { slot: acc0 })
        .op(Op::LoadAt { ty: DINT })
        .op(Op::LoadThis {
            ty: DINT,
            offset: 0,
        })
        .op(Op::Add { ty: IntType::I32 })
        .op(Op::RefGet { slot: acc0 })
        .op(Op::StoreAt { ty: DINT })
        .op(Op::Ret);
    let base_add = b.function_with("Base_Add", 8, 0, 1);

    // Derived.AddTo(VAR_IN_OUT acc : DINT): acc := acc + this.val * 10.
    // Also has a hidden ref (slot 1) to check hidden refs are zeroed on CALL_V!
    let acc1 = b.reference(4);
    let _hidden = b.reference(4);
    b.op(Op::RefGet { slot: acc1 })
        .op(Op::LoadAt { ty: DINT })
        .op(Op::LoadThis {
            ty: DINT,
            offset: 0,
        })
        .op(Op::PushI { value: 10 })
        .op(Op::Mul { ty: IntType::I32 })
        .op(Op::Add { ty: IntType::I32 })
        .op(Op::RefGet { slot: acc1 })
        .op(Op::StoreAt { ty: DINT })
        .op(Op::Ret);
    let derived_add = b.function_with("Derived_Add", 16, 0, 1);

    let _blk0 = b.block_info(8, &[0]);
    let blk1 = b.block_info(16, &[0, 1]);
    let fam_add = b.family(&[4], 0, &[base_add, derived_add]);

    // Helper(VAR_IN_OUT obj : Base, VAR_IN_OUT acc : DINT): calls obj.AddTo(acc) via REF_GET!
    let obj_ref = b.reference(8);
    let acc_ref = b.reference(4);
    b.op(Op::RefGet { slot: acc_ref })
        .op(Op::RefArg { slot: 0 })
        .op(Op::RefGet { slot: obj_ref })
        .op(Op::CallV {
            family: fam_add,
            by: 0,
        })
        .op(Op::Ret);
    let helper = b.function_with("Helper", 0, 0, 2);

    // Main passes tagged Derived into Helper via VAR_IN_OUT -> must dispatch to Derived_Add!
    b.op(Op::Addr { at: derived_inst })
        .op(Op::AsBlock { block: blk1 })
        .op(Op::RefArg { slot: 0 })
        .op(Op::Addr { at: out_var })
        .op(Op::RefArg { slot: 1 })
        .op(call(helper))
        .op(Op::Ret);

    let mut prog = b.build();
    prog.tasks[0].refs = 8;
    let mut machine = start(prog);
    scan(&mut machine).unwrap();
    assert_eq!(dint(&machine, out_var), 70);
}

#[test]
fn null_ref_triggers_f0006() {
    // 1. Direct ADDR 0 -> CALL_V -> F0006.
    // 2. ADDR 0 -> AS_BLOCK 0 -> CALL_V -> F0006.
    // 3. Uninitialized hidden ref REF_GET -> CALL_V -> F0006.
    for case in 0..3 {
        let mut b = Builder::new();
        b.var(&[0; 16]);
        b.op(Op::Ret);
        let m = b.function("M", 16);
        let blk = b.block_info(16, &[0]);
        let fam = b.family(&[], 0, &[m]);
        match case {
            0 => {
                b.op(Op::Addr { at: 0 })
                    .op(Op::CallV { family: fam, by: 0 })
                    .op(Op::Ret);
            }
            1 => {
                b.op(Op::Addr { at: 0 })
                    .op(Op::AsBlock { block: blk })
                    .op(Op::CallV { family: fam, by: 0 })
                    .op(Op::Ret);
            }
            _ => {
                let hidden = b.reference(16);
                b.op(Op::RefGet { slot: hidden })
                    .op(Op::CallV { family: fam, by: 0 })
                    .op(Op::Ret);
            }
        }
        let mut machine = start(b.build());
        let fault = scan(&mut machine).unwrap_err();
        assert_eq!(fault.error, VmError::NullRef, "case {case}");
        assert_eq!(fault.error.code(), "F0006");
    }

    // Verify VmFault.this strips the upper 32-bit block tag when faulting inside a virtual method.
    let mut b = Builder::new();
    let inst = b.var(&[0; 16]);
    b.op(Op::Addr { at: 0 })
        .op(Op::CallV { family: 0, by: 0 })
        .op(Op::Ret);
    let m = b.function("M", 16);
    let _blk0 = b.block_info(16, &[0]);
    let blk1 = b.block_info(16, &[0, 1]);
    let fam = b.family(&[], 0, &[m, m]);
    b.op(Op::Addr { at: inst })
        .op(Op::AsBlock { block: blk1 })
        .op(Op::CallV { family: fam, by: 0 })
        .op(Op::Ret);
    let mut machine = start(b.build());
    let fault = scan(&mut machine).unwrap_err();
    assert_eq!(fault.error, VmError::NullRef);
    assert_eq!(fault.this, inst);
}

#[test]
fn recursive_call_v_allows_128_open_calls_and_faults_at_129_with_f0007() {
    let build_recursive = |initial_depth: i32, with_static_helper: bool| {
        let mut b = Builder::new();
        let inst = b.var(&initial_depth.to_le_bytes()); // this+0 = remaining depth
        let hits = b.var(&0i32.to_le_bytes());

        let helper = if with_static_helper {
            b.op(Op::Ret);
            Some(b.function_with("Helper", 0, 0, 0))
        } else {
            None
        };

        // Method Rec:
        // hits += 1;
        // IF this.rem > 0 THEN this.rem -= 1; THIS.Rec(); END_IF;
        let done = b.label();
        b.op(load(DINT, hits))
            .op(Op::PushI { value: 1 })
            .op(Op::Add { ty: IntType::I32 })
            .op(store(DINT, hits));
        if let Some(h) = helper {
            b.op(Op::Call { function: h, by: 0 });
        }
        b.op(Op::LoadThis {
            ty: DINT,
            offset: 0,
        })
        .op(Op::PushI { value: 0 })
        .op(Op::CmpI {
            cmp: Cmp::Gt,
            unsigned: false,
        })
        .op(Op::JumpF { to: done });
        b.op(Op::LoadThis {
            ty: DINT,
            offset: 0,
        })
        .op(Op::PushI { value: 1 })
        .op(Op::Sub { ty: IntType::I32 })
        .op(Op::StoreThis {
            ty: DINT,
            offset: 0,
        });
        b.op(Op::AddrThis { offset: 0 })
            .op(Op::CallV { family: 0, by: 0 });
        b.place(done).op(Op::Ret);
        let rec = b.function_with("Rec", 4, 0, 0);

        let blk = b.block_info(4, &[0]);
        let fam = b.family(&[], 0, &[rec]);

        // Main calls Rec once (that is open call #2: Main + Rec).
        b.op(Op::Addr { at: inst })
            .op(Op::AsBlock { block: blk })
            .op(Op::CallV { family: fam, by: 0 })
            .op(Op::Ret);
        (b.build_with(0), hits)
    };

    // Without static helper: Main (1) + 127 Rec calls = 128 open calls -> rem = 126 succeeds!
    assert_eq!(MAX_DYNAMIC_CALLS, 128);
    let (prog, hits) = build_recursive(126, false);
    let mut machine = start(prog);
    scan(&mut machine).unwrap();
    assert_eq!(dint(&machine, hits), 127);

    // 129th open call (rem = 127 -> 128 Rec calls + Main = 129) -> F0007!
    let (prog, _) = build_recursive(127, false);
    let mut machine = start(prog);
    let fault = scan(&mut machine).unwrap_err();
    assert_eq!(fault.error, VmError::TooDeep);
    assert_eq!(fault.error.code(), "F0007");

    // With static helper (Rec.need_calls = 2):
    // Main (1) + 126 Rec calls + Helper (1) = 128 open calls -> rem = 125 succeeds!
    let (prog, hits) = build_recursive(125, true);
    let mut machine = start(prog);
    scan(&mut machine).unwrap();
    assert_eq!(dint(&machine, hits), 126);

    // rem = 126 -> 127th Rec call needs 2 -> 1 + 126 + 2 = 129 > 128 -> F0007!
    let (prog, _) = build_recursive(126, true);
    let mut machine = start(prog);
    let fault = scan(&mut machine).unwrap_err();
    assert_eq!(fault.error, VmError::TooDeep);
}

#[test]
fn frame_budget_faults_with_f0007_and_isolates_tasks() {
    // 1. Virtual callee with static helper whose combined frames exceed task.frames -> F0007.
    let build_frame_test = |by: u32, task_frames: u32| {
        let mut b = Builder::new();
        let inst = b.var(&[0; 8]);
        // Helper needs 32 bytes of frame.
        b.op(Op::PushI { value: 1 })
            .op(Op::StoreFrame {
                ty: DINT,
                offset: 28,
            })
            .op(Op::Ret);
        let helper = b.function_with("Helper", 0, 32, 0);

        // Method M has window 16, calls Helper at by=32 -> M.need_frames = 64!
        b.op(Op::Call {
            function: helper,
            by: 32,
        })
        .op(Op::Ret);
        let m = b.function_with("M", 8, 16, 0);

        let blk = b.block_info(8, &[0]);
        let fam = b.family(&[], 0, &[m]);
        b.op(Op::Addr { at: inst })
            .op(Op::AsBlock { block: blk })
            .op(Op::CallV { family: fam, by })
            .op(Op::Ret);
        let mut prog = b.build_with(16);
        prog.tasks[0].frames = task_frames;
        prog.memory_len = prog.frames + task_frames;
        prog
    };

    // by = 16 + need_frames = 64 = 80 <= 80 -> succeeds!
    let mut m_ok = start(build_frame_test(16, 80));
    scan(&mut m_ok).unwrap();

    // by = 24 + need_frames = 64 = 88 > 80 -> F0007!
    let mut m_err = start(build_frame_test(24, 80));
    assert_eq!(scan(&mut m_err).unwrap_err().error, VmError::TooDeep);

    // 2. Multi-task isolation: Task 0 cannot overflow into Task 1's frame slice via CALL_V.
    let mut b = Builder::new();
    let inst = b.var(&[0; 8]);
    b.op(Op::PushI { value: 0x55 })
        .op(Op::StoreFrame {
            ty: DINT,
            offset: 0,
        })
        .op(Op::Ret);
    let m = b.function_with("M", 8, 32, 0);
    let blk = b.block_info(8, &[0]);
    let fam = b.family(&[], 0, &[m]);

    // Task 0 (frames = 64): calls M at by = 40 -> 40 + 32 = 72 > 64 -> must fault F0007 even
    // though Task 1's 64 bytes sit right behind Task 0's frame slice!
    b.op(Op::Addr { at: inst })
        .op(Op::AsBlock { block: blk })
        .op(Op::CallV {
            family: fam,
            by: 40,
        })
        .op(Op::Ret);
    let p0 = b.function_with("Prog0", 0, 16, 0);

    b.op(Op::Ret);
    let p1 = b.function_with("Prog1", 0, 16, 0);

    let prog = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        10_000,
        vec![
            TaskInfo {
                name: "Fast".to_string(),
                every: 1,
                programs: Box::new([p0]),
                written: [0; OUTPUT_BYTES],
                frames: 64,
                refs: 0,
            },
            TaskInfo {
                name: "Slow".to_string(),
                every: 2,
                programs: Box::new([p1]),
                written: [0; OUTPUT_BYTES],
                frames: 64,
                refs: 0,
            },
        ],
    );
    let mut machine = start(prog);
    let fault = scan(&mut machine).unwrap_err();
    assert_eq!(fault.error, VmError::TooDeep);
    assert_eq!(fault.task, 0);
}

#[test]
fn ref_budget_faults_with_f0007_even_with_var_in_out_recursion() {
    let build = |depth: i32, task_refs: u32| {
        let mut b = Builder::new();
        let inst = b.var(&depth.to_le_bytes());
        let acc = b.var(&0i32.to_le_bytes());

        // Method Rec(VAR_IN_OUT x : DINT) with 1 VAR_IN_OUT + 1 hidden ref (2 refs per call).
        // Calls itself recursively via CALL_V passing x on via REF_ARG 0.
        let x = b.reference(4);
        let _hidden = b.reference(4);
        let done = b.label();
        b.op(Op::RefGet { slot: x })
            .op(Op::LoadAt { ty: DINT })
            .op(Op::PushI { value: 1 })
            .op(Op::Add { ty: IntType::I32 })
            .op(Op::RefGet { slot: x })
            .op(Op::StoreAt { ty: DINT });
        b.op(Op::LoadThis {
            ty: DINT,
            offset: 0,
        })
        .op(Op::PushI { value: 0 })
        .op(Op::CmpI {
            cmp: Cmp::Gt,
            unsigned: false,
        })
        .op(Op::JumpF { to: done });
        b.op(Op::LoadThis {
            ty: DINT,
            offset: 0,
        })
        .op(Op::PushI { value: 1 })
        .op(Op::Sub { ty: IntType::I32 })
        .op(Op::StoreThis {
            ty: DINT,
            offset: 0,
        });
        b.op(Op::RefGet { slot: x })
            .op(Op::RefArg { slot: 0 })
            .op(Op::AddrThis { offset: 0 })
            .op(Op::CallV { family: 0, by: 0 });
        b.place(done).op(Op::Ret);
        let rec = b.function_with("Rec", 4, 0, 1);

        let blk = b.block_info(4, &[0]);
        let fam = b.family(&[4], 0, &[rec]);
        b.op(Op::Addr { at: acc })
            .op(Op::RefArg { slot: 0 })
            .op(Op::Addr { at: inst })
            .op(Op::AsBlock { block: blk })
            .op(Op::CallV { family: fam, by: 0 })
            .op(Op::Ret);
        let mut prog = b.build_with(0);
        prog.tasks[0].refs = task_refs;
        (prog, acc)
    };

    // Rec has 2 own refs + 1 in_out for its nested CALL_V -> need_refs = 3.
    // With task_refs = 7:
    // - Call 1: refs_end 0 + 3 <= 7 -> ok (refs_end becomes 2)
    // - Call 2: refs_end 2 + 3 <= 7 -> ok (refs_end becomes 4)
    // - Call 3: refs_end 4 + 3 <= 7 -> ok (refs_end becomes 6)
    // - Call 4: REF_ARG writes slot 6 (IN BOUNDS!), CALL_V checks 6 + 3 = 9 > 7 -> F0007 (NOT F0005)!
    let (prog, acc) = build(2, 7);
    let mut machine = start(prog);
    scan(&mut machine).unwrap();
    assert_eq!(dint(&machine, acc), 3);

    let (prog, _) = build(3, 7);
    let mut machine = start(prog);
    assert_eq!(scan(&mut machine).unwrap_err().error, VmError::TooDeep);
}

#[test]
fn made_up_files_trigger_f0005_for_bad_addresses_and_missing_family_entries() {
    // 1. Addresses outside [DATA_START..data_end] or straddling data_end into constants -> F0005.
    // Build a program with 16 bytes of data (192..208) followed by 32 bytes of constants (208..240)
    // before frames (240..), so AS_BLOCK 0 (size 16) verifies for all these addresses and CALL_V
    // must reject every one of them at runtime with F0005.
    let data_end = DATA_START + 16;
    let frames = DATA_START + 48;

    for bad_addr in [
        1,             // %I
        96,            // %Q
        180,           // unused gap between %Q and DATA_START
        data_end - 15, // straddles data_end into constants (block.size = 16)
        data_end,      // constants start
        frames + 8,    // inside Main's frame slice
    ] {
        let mut b = Builder::new();
        b.var(&[0; 48]); // 16 bytes data + 32 bytes constants in image
        b.op(Op::Ret);
        let m = b.function("M", 16);
        let blk = b.block_info(16, &[0]);
        let fam = b.family(&[], 0, &[m]);
        b.op(Op::Addr { at: bad_addr })
            .op(Op::AsBlock { block: blk })
            .op(Op::CallV { family: fam, by: 0 })
            .op(Op::Ret);
        let mut prog = b.build();
        prog.data_end = data_end;
        assert_eq!(prog.frames, frames);
        let mut machine = start(prog);
        let fault = scan(&mut machine).unwrap_err();
        assert_eq!(fault.error, VmError::Internal, "addr {bad_addr}");
    }

    // 2. Missing function in family: NO_FUNCTION, block_id < first, block_id >= first + len.
    for (block_to_tag, first, funcs) in [
        (0u16, 0u16, &[NO_FUNCTION, 0][..]), // NO_FUNCTION sentinel
        (0u16, 1u16, &[0][..]),              // block_id < first
        (1u16, 0u16, &[0][..]),              // block_id >= first + len
    ] {
        let mut b = Builder::new();
        let inst = b.var(&[0; 16]);
        b.op(Op::Ret);
        let m = b.function("M", 16);
        assert_eq!(m, 0);
        b.block_info(16, &[0]);
        b.block_info(16, &[0, 1]);
        let fam = b.family(&[], first, funcs);
        b.op(Op::Addr { at: inst })
            .op(Op::AsBlock {
                block: block_to_tag,
            })
            .op(Op::CallV { family: fam, by: 0 })
            .op(Op::Ret);
        let mut machine = start(b.build());
        let fault = scan(&mut machine).unwrap_err();
        assert_eq!(fault.error, VmError::Internal);
    }

    // 3. Untagged address (block tag = 0) when blocks is empty -> F0005.
    let mut b = Builder::new();
    let inst = b.var(&[0; 16]);
    let fam = b.family(&[], 0, &[]);
    b.op(Op::Addr { at: inst })
        .op(Op::CallV { family: fam, by: 0 })
        .op(Op::Ret);
    let mut machine = start(b.build());
    assert_eq!(scan(&mut machine).unwrap_err().error, VmError::Internal);
}

#[test]
fn scan_with_call_v_makes_zero_allocations() {
    let mut b = Builder::new();
    let inst = b.var(&5i32.to_le_bytes());
    let out = b.var(&0i32.to_le_bytes());
    let acc = b.reference(4);
    b.op(Op::RefGet { slot: acc })
        .op(Op::LoadAt { ty: DINT })
        .op(Op::LoadThis {
            ty: DINT,
            offset: 0,
        })
        .op(Op::Add { ty: IntType::I32 })
        .op(Op::RefGet { slot: acc })
        .op(Op::StoreAt { ty: DINT })
        .op(Op::Ret);
    let m = b.function_with("Add", 4, WINDOW, 1);
    let blk = b.block_info(4, &[0]);
    let fam = b.family(&[4], 0, &[m]);
    b.op(Op::Addr { at: out })
        .op(Op::RefArg { slot: 0 })
        .op(Op::Addr { at: inst })
        .op(Op::AsBlock { block: blk })
        .op(Op::CallV {
            family: fam,
            by: WINDOW,
        })
        .op(Op::Ret);
    let mut machine = start(b.build());
    let mut io = IoBytes::default();
    let work = measure(|| {
        for _ in 0..10 {
            machine.scan(1_000_000, &mut io).unwrap();
        }
    });
    assert_eq!(work.count_total, 0);
    assert_eq!(dint(&machine, out), 50);
}

#[test]
fn call_v_with_u32_max_by_faults_with_f0007() {
    let mut b = Builder::new();
    let inst = b.var(&[0; 8]);
    b.op(Op::Ret);
    let m = b.function_with("M", 8, 8, 0);
    let blk = b.block_info(8, &[0]);
    let fam = b.family(&[], 0, &[m]);

    b.op(Op::Addr { at: inst })
        .op(Op::AsBlock { block: blk })
        .op(Op::CallV {
            family: fam,
            by: u32::MAX,
        })
        .op(Op::Ret);
    let mut machine = start(b.build());
    let fault = scan(&mut machine).unwrap_err();
    assert_eq!(fault.error, VmError::TooDeep);
    assert_eq!(fault.error.code(), "F0007");
}

#[test]
fn slow_task_pause_and_resume_inside_nested_call_v() {
    // Slow task (every = 2, tiny slice = 3 steps) executes nested recursive CALL_V passing a
    // VAR_IN_OUT accumulator and an instance across 5 levels while a fast task runs every scan.
    // Every statement in the method is marked so the slow task pauses and resumes right in the
    // middle of nested virtual calls, proving 64-bit tags in `call.this`, `callers`, `refs`, and
    // `stack` survive pause/resume across scans.
    let mut b = Builder::new();
    let fast_ticks = b.var(&0i32.to_le_bytes());
    let slow_sum = b.var(&0i32.to_le_bytes());
    // Instance: [0..4] remaining depth = 5, [4..8] per-call increment = 7.
    let mut inst_bytes = [0u8; 8];
    inst_bytes[0..4].copy_from_slice(&5i32.to_le_bytes());
    inst_bytes[4..8].copy_from_slice(&7i32.to_le_bytes());
    let inst = b.var(&inst_bytes);

    let fam_id = 0u16;
    let acc_slot = b.reference(4);
    let skip = b.label();
    let mark0 = b.here();
    // *acc += this.inc
    b.op(Op::RefGet { slot: acc_slot })
        .op(Op::LoadAt { ty: DINT })
        .op(Op::LoadThis {
            ty: DINT,
            offset: 4,
        })
        .op(Op::Add { ty: IntType::I32 })
        .op(Op::RefGet { slot: acc_slot })
        .op(Op::StoreAt { ty: DINT });
    let mark1 = b.here();
    // if this.rem > 1 { this.rem -= 1; THIS.Rec(acc); }
    b.op(Op::LoadThis {
        ty: DINT,
        offset: 0,
    })
    .op(Op::PushI { value: 1 })
    .op(Op::CmpI {
        cmp: Cmp::Gt,
        unsigned: false,
    })
    .op(Op::JumpF { to: skip });
    let mark2 = b.here();
    b.op(Op::LoadThis {
        ty: DINT,
        offset: 0,
    })
    .op(Op::PushI { value: 1 })
    .op(Op::Sub { ty: IntType::I32 })
    .op(Op::StoreThis {
        ty: DINT,
        offset: 0,
    });
    let mark3 = b.here();
    b.op(Op::RefGet { slot: acc_slot })
        .op(Op::RefArg { slot: 0 })
        .op(Op::AddrThis { offset: 0 })
        .op(Op::CallV {
            family: fam_id,
            by: 16,
        });
    b.place(skip).op(Op::Ret);
    let rec = b.function_with("Rec", 8, 16, 1);

    let blk = b.block_info(8, &[0]);
    let fam = b.family(&[4], 0, &[rec]);
    assert_eq!(fam, fam_id);

    // Fast task program: fast_ticks += 1
    b.op(load(DINT, fast_ticks))
        .op(Op::PushI { value: 1 })
        .op(Op::Add { ty: IntType::I32 })
        .op(store(DINT, fast_ticks))
        .op(Op::Ret);
    let fast_prog = b.function_with("FastProg", 0, 16, 0);

    // Slow task program: calls inst.Rec(slow_sum) once when inst.rem > 0
    b.op(Op::Addr { at: slow_sum })
        .op(Op::RefArg { slot: 0 })
        .op(Op::Addr { at: inst })
        .op(Op::AsBlock { block: blk })
        .op(Op::CallV {
            family: fam,
            by: 16,
        })
        .op(Op::Ret);
    let slow_prog = b.function_with("SlowProg", 0, 16, 0);

    let mut prog = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        3, // tiny slice forces multiple pauses mid-CALL_V!
        vec![
            TaskInfo {
                name: "Fast".to_string(),
                every: 1,
                programs: Box::new([fast_prog]),
                written: [0; OUTPUT_BYTES],
                frames: 32,
                refs: 0,
            },
            TaskInfo {
                name: "Slow".to_string(),
                every: 20,
                programs: Box::new([slow_prog]),
                written: [0; OUTPUT_BYTES],
                frames: 16 * 16,
                refs: 16,
            },
        ],
    );
    for pc in [mark0, mark1, mark2, mark3] {
        prog.marks[(pc as usize) >> 3] |= 1 << (pc & 7);
    }

    let mut machine = start(prog);
    // Scan 1: slow task starts and MUST pause mid-CALL_V (still open!).
    scan(&mut machine).unwrap();
    assert!(machine.is_open(), "slow task should pause mid-CALL_V");
    assert_eq!(dint(&machine, fast_ticks), 1);

    // Keep scanning until slow task completes its first run.
    let mut scans = 1;
    while machine.is_open() {
        scan(&mut machine).unwrap();
        scans += 1;
        assert!(scans < 20, "slow task did not finish within 20 scans");
    }
    assert!(scans > 2, "expected multiple paused scans, got {scans}");
    assert_eq!(dint(&machine, fast_ticks), scans);
    // 5 nested recursive calls * 7 = 35!
    assert_eq!(dint(&machine, slow_sum), 35);
    assert_eq!(machine.tasks()[1].ends, 1);
}
