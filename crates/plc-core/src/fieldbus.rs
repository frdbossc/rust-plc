//! Fieldbus backend trait separating control logic from hardware drivers.

use crate::types::{PlcError, ProcessImage};

/// Optional Distributed Clocks (DC) phase correction returned by fieldbus masters
/// (such as EtherCAT DC SYNC0) to steer the RT thread wakeup deadline into phase
/// lock with the fieldbus reference clock.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ClockSyncOffset {
    /// Signed phase adjustment in nanoseconds added to the next wakeup deadline.
    pub adjust_ns: i64,
}

/// Cyclic fieldbus driver contract (EtherCAT, CANopen, Modbus, Simulator, etc.).
///
/// Implementations must avoid heap allocation, blocking syscalls, and locks
/// inside `read_inputs` and `write_outputs` when running in the RT thread.
pub trait Fieldbus<
    const DI: usize,
    const DO: usize,
    const AI: usize,
    const AO: usize,
    const AXES: usize,
>
{
    /// Initializes bus topology, configures PDO mappings, and transitions slaves to OP.
    fn init(&mut self) -> Result<(), PlcError>;

    /// Copies the latest physical inputs and drive feedback into `image`.
    fn read_inputs(
        &mut self,
        image: &mut ProcessImage<DI, DO, AI, AO, AXES>,
    ) -> Result<(), PlcError>;

    /// Transmits digital/analog outputs and drive commands from `image`.
    fn write_outputs(&mut self, image: &ProcessImage<DI, DO, AI, AO, AXES>)
        -> Result<(), PlcError>;

    /// Optional Distributed Clocks drift correction hook (defaults to 0 ns).
    #[inline]
    fn clock_sync_offset(&self) -> ClockSyncOffset {
        ClockSyncOffset { adjust_ns: 0 }
    }

    /// Drops outputs and disables drives into a safe state on shutdown or fault.
    fn safe_stop(&mut self);

    /// Returns `true` when the bus is healthy and exchanging cyclic frames.
    fn is_operational(&self) -> bool;

    /// Human-readable backend identifier (e.g., `"sim"`, `"ethercat"`, `"modbus-tcp"`).
    fn name(&self) -> &str;
}
