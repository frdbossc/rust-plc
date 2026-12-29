//! Fixed-size, zero-allocation PLC process image and fieldbus data types.

/// Errors reported by fieldbus backends, drives, or runtime supervision.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PlcError {
    FieldbusNotInitialized,
    FieldbusFault,
    CommunicationLost,
    DriveFault {
        axis: usize,
        code: u16,
    },
    /// So long after the end of the last scan did this one start.
    ScanLate {
        us: u32,
    },
    ScanTooLong {
        us: u32,
    },
    ScanOverrunLimit {
        consecutive: u32,
    },
    InvalidState,
    InvalidConfig,
}

/// Bit-addressed digital IO bank (mirrors IEC 61131-3 `%I` / `%Q` byte banks).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DigitalIo<const BYTES: usize> {
    bytes: [u8; BYTES],
}

impl<const BYTES: usize> Default for DigitalIo<BYTES> {
    fn default() -> Self {
        Self { bytes: [0; BYTES] }
    }
}

impl<const BYTES: usize> DigitalIo<BYTES> {
    pub const fn new() -> Self {
        Self { bytes: [0; BYTES] }
    }

    pub const fn bit_capacity(&self) -> usize {
        BYTES * 8
    }

    /// Reads bit at `(byte, bit)`. Returns `false` if out of bounds.
    #[inline]
    pub fn get(&self, byte: usize, bit: u8) -> bool {
        if byte >= BYTES || bit >= 8 {
            return false;
        }
        (self.bytes[byte] & (1u8 << bit)) != 0
    }

    /// Writes bit at `(byte, bit)`. No-op if out of bounds.
    #[inline]
    pub fn set(&mut self, byte: usize, bit: u8, value: bool) {
        if byte >= BYTES || bit >= 8 {
            return;
        }
        let mask = 1u8 << bit;
        if value {
            self.bytes[byte] |= mask;
        } else {
            self.bytes[byte] &= !mask;
        }
    }

    /// Reads a raw byte. Returns `0` if out of bounds.
    #[inline]
    pub fn byte(&self, idx: usize) -> u8 {
        self.bytes.get(idx).copied().unwrap_or(0)
    }

    /// Writes a raw byte. No-op if out of bounds.
    #[inline]
    pub fn set_byte(&mut self, idx: usize, val: u8) {
        if let Some(slot) = self.bytes.get_mut(idx) {
            *slot = val;
        }
    }

    #[inline]
    pub fn as_bytes(&self) -> &[u8; BYTES] {
        &self.bytes
    }

    #[inline]
    pub fn as_bytes_mut(&mut self) -> &mut [u8; BYTES] {
        &mut self.bytes
    }

    #[inline]
    pub fn clear(&mut self) {
        self.bytes = [0; BYTES];
    }
}

/// CiA 402 Modes of Operation (object `0x6060` / `0x6061`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(i8)]
pub enum DriveMode {
    NoMode = 0,
    ProfilePosition = 1,
    ProfileVelocity = 3,
    Homing = 6,
    CyclicSyncPosition = 8,
    CyclicSyncVelocity = 9,
    CyclicSyncTorque = 10,
}

impl DriveMode {
    pub fn from_i8(val: i8) -> Self {
        match val {
            1 => Self::ProfilePosition,
            3 => Self::ProfileVelocity,
            6 => Self::Homing,
            8 => Self::CyclicSyncPosition,
            9 => Self::CyclicSyncVelocity,
            10 => Self::CyclicSyncTorque,
            _ => Self::NoMode,
        }
    }
}

/// Feedback PDO frame from one CiA 402 servo/stepper axis.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AxisFeedback {
    /// CiA 402 Statusword (`0x6041`).
    pub status_word: u16,
    /// CiA 402 Modes of operation display (`0x6061`).
    pub mode_display: i8,
    /// Actual position in drive counts (`0x6064`).
    pub actual_position: i32,
    /// Actual velocity in drive counts/s (`0x606C`).
    pub actual_velocity: i32,
    /// Actual torque in per-mille of rated torque (`0x6077`).
    pub actual_torque: i16,
    /// Active error code (`0x603F`), `0` if healthy.
    pub error_code: u16,
}

/// Command PDO frame sent to one CiA 402 servo/stepper axis.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct AxisCommand {
    /// CiA 402 Controlword (`0x6040`).
    pub control_word: u16,
    /// CiA 402 Modes of operation (`0x6060`).
    pub mode_of_op: i8,
    /// Target position in drive counts (`0x607A`).
    pub target_position: i32,
    /// Target velocity in drive counts/s (`0x60FF`).
    pub target_velocity: i32,
    /// Target torque in per-mille of rated torque (`0x6071`).
    pub target_torque: i16,
}

/// Fixed-size feedback from an EtherCAT encoder or high-speed counter terminal
/// (e.g., Beckhoff `EL5101` incremental ABZ or `EL5001` SSI absolute).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct EncoderInput {
    pub position: i32,
    pub latch_value: i32,
    pub status: u16,
    pub error: bool,
}

/// Command to an EtherCAT encoder / high-speed counter terminal (`EL5101`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct EncoderCommand {
    pub set_counter: bool,
    pub enable_latch_c: bool,
    pub enable_latch_ext_pos: bool,
    pub set_value: i32,
}

/// Quality classification for an I/O channel or tag value.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum IoQuality {
    #[default]
    Good,
    Uncertain,
    Bad,
}

impl IoQuality {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Good => "good",
            Self::Uncertain => "uncertain",
            Self::Bad => "bad",
        }
    }
}

/// Hardware status reported by an input terminal channel (e.g. Beckhoff `EL3xxx` / `EL5xxx`).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelStatus {
    /// Raw terminal status word (e.g. Beckhoff EL3xxx / EL5xxx TxPDO status).
    pub raw: u16,
    /// Input signal below measuring range (under-range).
    pub underrange: bool,
    /// Input signal above measuring range (over-range).
    pub overrange: bool,
    /// Channel hardware fault (wire break / open circuit / invalid TxPDO / encoder error).
    pub error: bool,
}

impl ChannelStatus {
    pub const fn is_good(self) -> bool {
        !self.error && !self.underrange && !self.overrange
    }

    pub const fn quality(self) -> IoQuality {
        if self.error {
            IoQuality::Bad
        } else if self.overrange || self.underrange {
            IoQuality::Uncertain
        } else {
            IoQuality::Good
        }
    }
}

/// Complete fixed-size cyclic process image exchanged every scan cycle.
///
/// Template parameters:
/// - `DI`: Digital input byte count (`DI * 8` bits)
/// - `DO`: Digital output byte count (`DO * 8` bits)
/// - `AI`: Analog input channels (`i32` raw counts)
/// - `AO`: Analog output channels (`i32` raw counts)
/// - `AXES`: Number of CiA 402 drive axes
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ProcessImage<
    const DI: usize,
    const DO: usize,
    const AI: usize,
    const AO: usize,
    const AXES: usize,
> {
    pub di: DigitalIo<DI>,
    pub dq: DigitalIo<DO>,
    pub ai: [i32; AI],
    pub ai_status: [ChannelStatus; AI],
    pub aq: [i32; AO],
    pub axes_in: [AxisFeedback; AXES],
    pub axes_out: [AxisCommand; AXES],
    pub encoders_in: [EncoderInput; 4],
    pub encoders_out: [EncoderCommand; 4],
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize, const AXES: usize> Default
    for ProcessImage<DI, DO, AI, AO, AXES>
{
    fn default() -> Self {
        Self::new()
    }
}

/// Configured safe values applied to digital and analog outputs in `FAULT`.
/// All outputs default to off (`false` / `0`), and all axes stop (`AxisCommand::default()`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SafeOutputs<const DO: usize, const AO: usize> {
    pub dq: DigitalIo<DO>,
    pub aq: [i32; AO],
}

impl<const DO: usize, const AO: usize> Default for SafeOutputs<DO, AO> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const DO: usize, const AO: usize> SafeOutputs<DO, AO> {
    pub const fn new() -> Self {
        Self {
            dq: DigitalIo::new(),
            aq: [0; AO],
        }
    }
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize, const AXES: usize>
    ProcessImage<DI, DO, AI, AO, AXES>
{
    pub fn new() -> Self {
        Self {
            di: DigitalIo::new(),
            dq: DigitalIo::new(),
            ai: [0; AI],
            ai_status: [ChannelStatus::default(); AI],
            aq: [0; AO],
            axes_in: [AxisFeedback::default(); AXES],
            axes_out: [AxisCommand::default(); AXES],
            encoders_in: [EncoderInput::default(); 4],
            encoders_out: [EncoderCommand::default(); 4],
        }
    }

    /// Takes over all outputs of `other`; the inputs stay.
    pub fn copy_outputs_from(&mut self, other: &Self) {
        self.dq = other.dq;
        self.aq = other.aq;
        self.axes_out = other.axes_out;
        self.encoders_out = other.encoders_out;
    }

    /// Clears all digital, analog, and drive outputs to a safe zero state.
    pub fn clear_outputs(&mut self) {
        self.dq.clear();
        self.aq = [0; AO];
        self.axes_out = [AxisCommand::default(); AXES];
        self.encoders_out = [EncoderCommand::default(); 4];
    }

    /// Applies configured safe values to digital and analog outputs and stops all axes and
    /// encoder commands.
    pub fn apply_safe_outputs(&mut self, safe: &SafeOutputs<DO, AO>) {
        self.dq = safe.dq;
        self.aq = safe.aq;
        self.axes_out = [AxisCommand::default(); AXES];
        self.encoders_out = [EncoderCommand::default(); 4];
    }
}

/// Converts a raw analog module count to engineering units with clamping.
#[inline]
pub fn scale_raw_to_eng(raw: i32, raw_min: i32, raw_max: i32, eng_min: f64, eng_max: f64) -> f64 {
    let raw_span = (raw_max - raw_min) as f64;
    if raw_span.abs() < f64::EPSILON {
        return eng_min;
    }
    let ratio = ((raw - raw_min) as f64 / raw_span).clamp(0.0, 1.0);
    eng_min + ratio * (eng_max - eng_min)
}

/// Converts engineering units to a raw analog module count with clamping.
#[inline]
pub fn scale_eng_to_raw(eng: f64, eng_min: f64, eng_max: f64, raw_min: i32, raw_max: i32) -> i32 {
    let eng_span = eng_max - eng_min;
    if eng_span.abs() < f64::EPSILON {
        return raw_min;
    }
    let ratio = ((eng - eng_min) / eng_span).clamp(0.0, 1.0);
    let raw = raw_min as f64 + ratio * (raw_max - raw_min) as f64;
    let lo = raw_min.min(raw_max);
    let hi = raw_min.max(raw_max);
    (raw as i32).clamp(lo, hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digital_io_bit_access() {
        let mut io = DigitalIo::<2>::new();
        assert!(!io.get(0, 3));
        io.set(0, 3, true);
        io.set(1, 7, true);
        assert!(io.get(0, 3));
        assert!(io.get(1, 7));
        assert_eq!(io.byte(0), 0b0000_1000);
        assert_eq!(io.byte(1), 0b1000_0000);
        io.set(0, 3, false);
        assert!(!io.get(0, 3));
        io.set(99, 0, true); // safe out-of-bounds
        assert!(!io.get(99, 0));
    }

    #[test]
    fn analog_scaling_round_trip() {
        let eng = scale_raw_to_eng(13824, 0, 27648, 0.0, 100.0);
        assert!((eng - 50.0).abs() < 1e-6);
        let raw = scale_eng_to_raw(eng, 0.0, 100.0, 0, 27648);
        assert_eq!(raw, 13824);
        assert_eq!(scale_eng_to_raw(250.0, 0.0, 100.0, 0, 27648), 27648);
    }

    #[test]
    fn channel_status_quality_mapping() {
        let good = ChannelStatus::default();
        assert!(good.is_good());
        assert_eq!(good.quality(), IoQuality::Good);
        assert_eq!(good.quality().as_str(), "good");

        let under = ChannelStatus {
            raw: 0x0001,
            underrange: true,
            overrange: false,
            error: false,
        };
        assert!(!under.is_good());
        assert_eq!(under.quality(), IoQuality::Uncertain);
        assert_eq!(under.quality().as_str(), "uncertain");

        let over = ChannelStatus {
            raw: 0x0002,
            underrange: false,
            overrange: true,
            error: false,
        };
        assert!(!over.is_good());
        assert_eq!(over.quality(), IoQuality::Uncertain);

        let err = ChannelStatus {
            raw: 0x0042,
            underrange: false,
            overrange: true,
            error: true,
        };
        assert!(!err.is_good());
        assert_eq!(err.quality(), IoQuality::Bad);
        assert_eq!(err.quality().as_str(), "bad");
    }
}
