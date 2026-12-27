//! General-purpose `PlcProgram` implementation powered by `plc_vm::VmState`
//! with wait-free bumpless `TripleBuffer<VmProgram>` hot-reload.
//!
//! Runs *any* machine compiled from IEC 61131-3 ST/SCL on `CyclicEngine` with
//! zero heap allocations and automatic safe-state shutdown on VM faults.

use plc_core::{PlcProgram, ProcessImage, ScanContext};
use plc_rt::TripleBufferReader;
use plc_vm::{VmFault, VmProgram, VmState};

pub struct VmPlcProgram {
    active: VmProgram,
    program_rx: Option<TripleBufferReader<VmProgram>>,
    pub state: VmState,
    pub last_error: Option<VmFault>,
}

impl VmPlcProgram {
    pub fn new(initial: VmProgram, program_rx: Option<TripleBufferReader<VmProgram>>) -> Self {
        Self {
            active: initial,
            program_rx,
            state: VmState::new(),
            last_error: None,
        }
    }

    pub fn active_program(&self) -> VmProgram {
        self.active
    }

    #[inline]
    fn poll_hot_reload(&mut self) {
        if let Some(ref mut rx) = self.program_rx {
            let incoming = *rx.read();
            if incoming.crc32 != self.active.crc32 {
                self.active = incoming;
                self.last_error = None;
            }
        }
    }
}

impl PlcProgram<8, 8, 8, 8, 2> for VmPlcProgram {
    fn step(&mut self, ctx: &ScanContext, io: &mut ProcessImage<8, 8, 8, 8, 2>) {
        self.poll_hot_reload();
        if let Err(err) = self.state.execute(&self.active, ctx.period_ns, io) {
            self.last_error = Some(err);
            io.clear_outputs();
        }
    }

    fn on_fault(&mut self, io: &mut ProcessImage<8, 8, 8, 8, 2>) {
        io.clear_outputs();
    }
}
