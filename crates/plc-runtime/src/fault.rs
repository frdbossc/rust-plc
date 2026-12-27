//! Why the PLC is in FAULT.

use std::fmt;

use plc_core::PlcError;
use plc_vm::VmFault;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Cause {
    /// The program stopped with an error.
    Program(VmFault),
    /// The same for the VM of phase 3. The place counts for this generation of the program.
    ProgramStopped {
        fault: plc_vm::v2::VmFault,
        generation: u32,
    },
    /// The scan engine ended by itself.
    Engine(PlcError),
    /// A bug: the scan thread panicked.
    Panic,
    /// No sign of life from the scan thread for this long.
    Hang { ms: u32 },
}

/// `Copy` and without text, so the scan can make one.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub cause: Cause,
    pub cycle: u64,
}

impl Fault {
    pub fn at(cycle: u64, cause: Cause) -> Self {
        Self { cause, cycle }
    }
}

impl Cause {
    /// The codes of `docs/design/phase-1.md`. Never 0.
    pub fn code(self) -> u16 {
        match self {
            Cause::Program(_) | Cause::ProgramStopped { .. } => 1,
            Cause::Engine(error) => match error {
                PlcError::FieldbusNotInitialized | PlcError::InvalidConfig => 2,
                PlcError::FieldbusFault | PlcError::InvalidState | PlcError::DriveFault { .. } => 3,
                PlcError::CommunicationLost => 4,
                PlcError::ScanLate { .. } | PlcError::ScanTooLong { .. } => 5,
                PlcError::ScanOverrunLimit { .. } => 6,
            },
            Cause::Panic => 7,
            Cause::Hang { .. } => 8,
        }
    }

    /// The bus did not start, or it failed.
    pub fn is_bus_fault(self) -> bool {
        matches!(self.code(), 2..=4)
    }
}

impl fmt::Display for Cause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Cause::Program(fault) => return write!(f, "Program error: {fault}"),
            // Where it is needs the program, see `Desk::fault_text`.
            Cause::ProgramStopped { fault, .. } => {
                let (code, error) = (fault.error.code(), fault.error);
                return write!(f, "Program error: {code}: {error}");
            }
            Cause::Engine(error) => match error {
                PlcError::FieldbusNotInitialized => "The fieldbus did not start",
                PlcError::InvalidConfig => "The fieldbus does not match the rack in machine.toml",
                PlcError::FieldbusFault | PlcError::InvalidState => "Fieldbus error",
                PlcError::DriveFault { axis, code } => {
                    return write!(f, "Drive {axis} reports error 0x{code:04X}");
                }
                PlcError::CommunicationLost => "The connection to the fieldbus is lost",
                PlcError::ScanLate { us } => {
                    let ms = f64::from(*us) / 1000.0;
                    return write!(f, "Watchdog: a scan started {ms:.1} ms after the last one");
                }
                PlcError::ScanTooLong { us } => {
                    let ms = f64::from(*us) / 1000.0;
                    return write!(f, "Watchdog: a scan took {ms:.1} ms");
                }
                PlcError::ScanOverrunLimit { consecutive } => {
                    return write!(f, "{consecutive} scans in a row took too long");
                }
            },
            Cause::Panic => "Internal error: the scan thread stopped",
            Cause::Hang { ms } => {
                return write!(f, "The scan hangs: no sign of life for {ms} ms");
            }
        };
        f.write_str(text)
    }
}
