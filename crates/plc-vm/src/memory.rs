//! The areas of the memory, the limits of a program, and which addresses exist.

/// The inputs `%I` stand at the start of the memory.
pub const INPUTS_START: u32 = 0;
/// Bytes of `%I`, also those that don't exist.
pub const INPUT_BYTES: usize = 96;
/// The outputs `%Q` follow the inputs.
pub const OUTPUTS_START: u32 = INPUTS_START + INPUT_BYTES as u32;
/// Bytes of `%Q`, also those that don't exist.
pub const OUTPUT_BYTES: usize = 80;
/// Bytes of `%I` and `%Q` together.
pub const IO_BYTES: usize = INPUT_BYTES + OUTPUT_BYTES;
/// The global variables and those of the PROGRAMs start here. What lies between the outputs and
/// this isn't used. The memory limit of a project counts from here.
pub const DATA_START: u32 = 192;

/// Most tasks in one program (R-16.1.4).
pub const MAX_TASKS: usize = 16;
/// Most PROGRAMs in one program (R-16.1.1).
pub const MAX_PROGRAMS: usize = 64;
/// Shortest scan time, in microseconds.
pub const MIN_SCAN_US: u32 = 250;
/// Longest scan time, in microseconds.
pub const MAX_SCAN_US: u32 = 1_000_000;
/// Default scan time, in microseconds.
pub const DEFAULT_SCAN_US: u32 = 1_000;
/// Default step budget of the shared slice for slow tasks (R-16.2.4).
pub const DEFAULT_STEPS_PER_SLICE: u32 = 100_000;
/// Most scans between two starts of a task: 3,600,000 ms at 250 us per scan (R-16.1.4).
pub const MAX_TASK_EVERY: u32 = 14_400_000;

/// The highest memory limit of a project (R-12.2.1), counted from [`DATA_START`].
pub const MAX_MEMORY: u32 = 16 * 1024 * 1024;
/// The highest `Program::memory_len`.
pub const MAX_MEMORY_LEN: u32 = DATA_START + MAX_MEMORY;
/// The highest step budget of a project (R-12.2.2).
pub const MAX_STEPS_PER_SCAN: u32 = 100_000_000;

/// Most instructions of a program (R-12.1.5).
pub const MAX_OPS: usize = 1_000_000;
/// Most entries in `Program::functions`, `indexes` and `cases`, and most references of all
/// functions together: their numbers have 16 bits.
pub const MAX_TABLE: usize = 1 << 16;
/// Most types of variables in a program (R-12.1.9).
pub const MAX_TYPES: usize = 1 << 16;
/// Most names of types, variables, members and values of enumerations (R-12.1.9).
pub const MAX_NAMES: usize = 250_000;
/// Most alarms of a program (R-12.1.11).
pub const MAX_ALARMS: u32 = 5_000;
/// Most references and interfaces in variables that keep their value (R-19.4.4).
pub const MAX_LINKS: u64 = 4_096;
/// Most rows of variables that references can point to, for all types together.
pub const MAX_RUNS: usize = 1 << 18;
/// Most values on the stack in one function (R-12.1.3).
pub const MAX_STACK: usize = 64;
/// Most functions that are active at the same time via static calls, with the PROGRAM (R-12.1.4).
pub const MAX_CALLS: usize = 32;
/// Most functions that are active at the same time with virtual calls (R-17.6.2).
pub const MAX_DYNAMIC_CALLS: usize = 128;
/// Places of the stack of the VM. A power of two, so that an index can be cut with `&`.
pub const STACK_PLACES: usize = MAX_STACK * MAX_DYNAMIC_CALLS;
const _: () = assert!(STACK_PLACES.is_power_of_two());

/// The longest STRING.
pub const MAX_TEXT: u8 = 254;
/// Most inputs of `MUX`, `MIN`, `MAX` and `CONCAT` (R-9.5.9).
pub const MAX_INPUTS: u8 = 16;
/// Longest name of a variable, type or POU, in bytes (R-1.3.3).
pub const MAX_NAME: usize = 128;
/// Most types inside types (R-12.1.2).
pub const MAX_TYPE_DEPTH: usize = 32;
/// Most dimensions of an array (R-4.5.2).
pub const MAX_DIMENSIONS: usize = 6;

/// The first multiple of `align` that isn't below `offset`. `align` is a power of two.
pub const fn align_up(offset: u32, align: u32) -> u32 {
    offset.next_multiple_of(align)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Area {
    /// `%I`
    Input,
    /// `%Q`
    Output,
}

/// Channels of the same size that lie one after the other in `%I` or `%Q`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Channels {
    pub area: Area,
    /// Byte of the first channel, as in the address.
    pub start: u32,
    /// Bytes of one channel.
    pub size: u32,
    pub count: u32,
}

/// Digital inputs, a channel for each byte.
pub const DIGITAL_INPUTS: Channels = Channels::new(Area::Input, 0, 1, 8);
/// Analog inputs, each an INT.
pub const ANALOG_INPUTS: Channels = Channels::new(Area::Input, 64, 2, 8);
/// Positions of the encoders, each a DINT.
pub const ENCODERS: Channels = Channels::new(Area::Input, 80, 4, 4);
/// Digital outputs, a channel for each byte.
pub const DIGITAL_OUTPUTS: Channels = Channels::new(Area::Output, 0, 1, 8);
/// Analog outputs, each an INT.
pub const ANALOG_OUTPUTS: Channels = Channels::new(Area::Output, 64, 2, 8);

/// The map of R-10.4.2. Provisional until phase 4.
pub const IO_MAP: [Channels; 5] = [
    DIGITAL_INPUTS,
    ANALOG_INPUTS,
    ENCODERS,
    DIGITAL_OUTPUTS,
    ANALOG_OUTPUTS,
];

impl Channels {
    const fn new(area: Area, start: u32, size: u32, count: u32) -> Self {
        Self {
            area,
            start,
            size,
            count,
        }
    }

    /// The byte of channel `n`, as in the address. `None` when there is no such channel.
    pub fn byte(&self, n: u32) -> Option<u32> {
        (n < self.count).then(|| self.start + n * self.size)
    }

    fn has(&self, byte: u32) -> bool {
        (self.start..self.start + self.count * self.size).contains(&byte)
    }
}

impl Area {
    /// Where byte `byte` of this area is in the memory.
    pub const fn address(self, byte: u32) -> u32 {
        match self {
            Self::Input => INPUTS_START + byte,
            Self::Output => OUTPUTS_START + byte,
        }
    }

    /// Whether all bytes from `byte` on exist (R-10.4.1).
    pub fn exists(self, byte: u32, len: u32) -> bool {
        let in_map = |byte: u32| IO_MAP.iter().any(|c| c.area == self && c.has(byte));
        byte.checked_add(len)
            .is_some_and(|end| len > 0 && len <= 8 && (byte..end).all(in_map))
    }
}
