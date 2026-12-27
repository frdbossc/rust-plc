//! Why the PLC is in FAULT.

use std::fmt;

use plc_core::PlcError;
use plc_vm::VmFault;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The program stopped with an error.
    Program(VmFault),
    /// The scan engine ended by itself.
    Engine(PlcError),
    /// A bug: the scan thread panicked.
    Panic,
}

/// `Copy` and without text, so the scan can make one.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub cause: Cause,
    pub cycle: u64,
}

impl Cause {
    /// The codes of `docs/design/phase-1.md`. Never 0.
    pub fn code(self) -> u16 {
        match self {
            Cause::Program(_) => 1,
            Cause::Engine(error) => match error {
                PlcError::FieldbusNotInitialized | PlcError::InvalidConfig => 2,
                PlcError::FieldbusFault | PlcError::InvalidState | PlcError::DriveFault { .. } => 3,
                PlcError::CommunicationLost => 4,
                PlcError::WatchdogTimeout => 5,
                PlcError::ScanOverrunLimit { .. } => 6,
            },
            Cause::Panic => 7,
        }
    }
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Cause::Program(fault) => return write!(f, "Program error: {fault}"),
            Cause::Engine(error) => match error {
                PlcError::FieldbusNotInitialized => "The fieldbus did not start",
                PlcError::InvalidConfig => "The fieldbus does not match the rack in machine.toml",
                PlcError::FieldbusFault | PlcError::InvalidState => "Fieldbus error",
                PlcError::DriveFault { axis, code } => {
                    return write!(f, "Drive {axis} reports error 0x{code:04X}");
                }
                PlcError::CommunicationLost => "The connection to the fieldbus is lost",
                PlcError::WatchdogTimeout => "Watchdog: a scan started much too late",
                PlcError::ScanOverrunLimit { consecutive } => {
                    return write!(f, "{consecutive} scans in a row took too long");
                }
            },
            Cause::Panic => "Internal error: the scan thread stopped",
        };
        f.write_str(text)
    }
}
