//! Pure-Rust EtherCAT MainDevice driver powered by `ethercrab`.
//!
//! Compile with `--features ethercat` on Linux to activate the physical line,
//! CoE SDO CiA 402 PDO configuration, Distributed
//! Clocks (`DC SYNC0`) system-time alignment, and PI phase-lock steering.

use std::time::Duration;

use plc_core::{
    ChannelStatus, ClockSyncOffset, EncoderCommand, EncoderInput, Fieldbus, PlcError, ProcessImage,
};
use plc_rt::{ErrorLimit, RtConfig};
use timing::Timing;

use crate::config::{
    AnalogChannelFormat, AnalogSlaveMapping, EncoderFormat, EncoderSlaveMapping, EtherCatConfig,
};
#[cfg(all(test, feature = "ethercat", target_os = "linux"))]
mod line_tests;
#[cfg(all(feature = "ethercat", target_os = "linux"))]
mod link;
#[cfg(all(feature = "ethercat", target_os = "linux"))]
mod live;
#[cfg(all(test, feature = "ethercat", target_os = "linux"))]
mod simulated_line;
mod timing;

use crate::dc_sync::DcClockPi;
use crate::line_check::Terminal;
use crate::status::{outputs_are_off, BusStatus};

/// Zero-allocation unpack of Beckhoff `EL5101` (incremental ABZ / HSC) or `EL5001` (SSI) TxPDO bytes.
#[inline]
pub fn unpack_encoder_input(raw: &[u8], map: &EncoderSlaveMapping) -> EncoderInput {
    match map.format {
        EncoderFormat::BeckhoffEl5101 => {
            if raw.len() < 10 {
                return EncoderInput {
                    error: true,
                    ..EncoderInput::default()
                };
            }
            let status = u16::from_le_bytes([raw[0], raw[1]]);
            let position = i32::from_le_bytes([raw[2], raw[3], raw[4], raw[5]]);
            let latch_value = i32::from_le_bytes([raw[6], raw[7], raw[8], raw[9]]);
            let error = (status & 0x0080) != 0; // open-circuit / error bit
            EncoderInput {
                position,
                latch_value,
                status,
                error,
            }
        }
        EncoderFormat::BeckhoffEl5001 => {
            if raw.len() < 6 {
                return EncoderInput {
                    error: true,
                    ..EncoderInput::default()
                };
            }
            let status = u16::from_le_bytes([raw[0], raw[1]]);
            let position = i32::from_le_bytes([raw[2], raw[3], raw[4], raw[5]]);
            let error = (status & 0x0003) != 0; // data error / frame error bits
            EncoderInput {
                position,
                latch_value: 0,
                status,
                error,
            }
        }
    }
}

/// Zero-allocation pack of `EncoderCommand` into Beckhoff `EL5101` 6-byte RxPDO.
#[inline]
pub fn pack_encoder_output(cmd: &EncoderCommand, map: &EncoderSlaveMapping, dst_raw: &mut [u8]) {
    if map.format != EncoderFormat::BeckhoffEl5101 || dst_raw.len() < 6 {
        return;
    }
    let mut ctrl: u16 = 0;
    if cmd.enable_latch_c {
        ctrl |= 0x0001;
    }
    if cmd.enable_latch_ext_pos {
        ctrl |= 0x0002;
    }
    if cmd.set_counter {
        ctrl |= 0x0004;
    }
    dst_raw[0..2].copy_from_slice(&ctrl.to_le_bytes());
    dst_raw[2..6].copy_from_slice(&cmd.set_value.to_le_bytes());
}

/// Decodes a Beckhoff `EL3xxx` analog input TxPDO status word.
///
/// - Bit 0 (`0x0001`): under-range
/// - Bit 1 (`0x0002`): over-range
/// - Bit 6 (`0x0040`): error (e.g. wire break / open circuit)
/// - Bit 14 (`0x4000`): TxPDO state invalid
#[inline]
pub fn decode_beckhoff_analog_status(raw: u16) -> ChannelStatus {
    ChannelStatus {
        raw,
        underrange: (raw & 0x0001) != 0,
        overrange: (raw & 0x0002) != 0,
        error: (raw & (0x0040 | 0x4000)) != 0,
    }
}

/// Zero-allocation unpack of Beckhoff `EL3xxx` analog input TxPDO bytes into `ProcessImage::ai`.
#[inline]
pub fn unpack_analog_inputs(raw: &[u8], map: &AnalogSlaveMapping, dst_ai: &mut [i32]) {
    let stride = map.ai_format.stride_bytes();
    let voff = map.ai_format.value_offset();
    for ch in 0..map.ai_channels {
        let base = ch * stride + voff;
        if let (Some(&lo), Some(&hi)) = (raw.get(base), raw.get(base + 1)) {
            if let Some(slot) = dst_ai.get_mut(map.ai_offset + ch) {
                *slot = i32::from(i16::from_le_bytes([lo, hi]));
            }
        }
    }
}

/// Zero-allocation unpack of Beckhoff `EL3xxx` analog input TxPDO bytes into `ProcessImage::ai`
/// and `ProcessImage::ai_status`.
#[inline]
pub fn unpack_analog_inputs_with_status(
    raw: &[u8],
    map: &AnalogSlaveMapping,
    dst_ai: &mut [i32],
    dst_status: &mut [ChannelStatus],
) {
    let stride = map.ai_format.stride_bytes();
    let voff = map.ai_format.value_offset();
    for ch in 0..map.ai_channels {
        let ch_base = ch * stride;
        let val_base = ch_base + voff;
        if let (Some(&lo), Some(&hi)) = (raw.get(val_base), raw.get(val_base + 1)) {
            if let Some(slot) = dst_ai.get_mut(map.ai_offset + ch) {
                *slot = i32::from(i16::from_le_bytes([lo, hi]));
            }
        }
        if let Some(slot) = dst_status.get_mut(map.ai_offset + ch) {
            *slot = match map.ai_format {
                AnalogChannelFormat::StatusAndI16 => {
                    if let (Some(&lo), Some(&hi)) = (raw.get(ch_base), raw.get(ch_base + 1)) {
                        decode_beckhoff_analog_status(u16::from_le_bytes([lo, hi]))
                    } else {
                        ChannelStatus::default()
                    }
                }
                AnalogChannelFormat::CompactI16 => ChannelStatus::default(),
            };
        }
    }
}

/// Zero-allocation pack of `ProcessImage::aq` values into Beckhoff `EL4xxx` analog output RxPDO bytes.
#[inline]
pub fn pack_analog_outputs(src_aq: &[i32], map: &AnalogSlaveMapping, dst_raw: &mut [u8]) {
    let stride = map.aq_format.stride_bytes();
    let voff = map.aq_format.value_offset();
    for ch in 0..map.aq_channels {
        let base = ch * stride + voff;
        if let Some(&val) = src_aq.get(map.aq_offset + ch) {
            let clamped = val.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            let bytes = clamped.to_le_bytes();
            if base + 1 < dst_raw.len() {
                dst_raw[base] = bytes[0];
                dst_raw[base + 1] = bytes[1];
            }
        }
    }
}

pub struct EtherCatAdapter {
    config: EtherCatConfig,
    #[cfg_attr(not(feature = "ethercat"), allow(dead_code))]
    timing: Timing,
    #[cfg_attr(not(feature = "ethercat"), allow(dead_code))]
    terminals: Vec<Terminal>,
    scan_rt: RtConfig,
    status: BusStatus,
    operational: bool,
    /// The outputs for the next frame are zeros.
    sends_zeros: bool,
    errors: ErrorLimit,
    dc_pi: DcClockPi,
    last_sync_offset: ClockSyncOffset,
    /// Used for the first start.
    #[cfg(all(feature = "ethercat", target_os = "linux"))]
    open: Option<link::Open>,
    /// `None` before the first start.
    #[cfg(all(feature = "ethercat", target_os = "linux"))]
    live: Option<live::Live>,
}

impl EtherCatAdapter {
    /// `terminals` are all devices of the rack. `scan_rt` is what the scan thread uses, and
    /// `scan_timeout` the time after which a terminal turns its outputs off when no frame comes.
    /// The error is for the user.
    pub fn new(
        config: EtherCatConfig,
        terminals: Vec<Terminal>,
        scan_rt: RtConfig,
        scan_timeout: Duration,
    ) -> Result<Self, String> {
        let period_ns = config.cycle_period_ns.max(100_000);
        let timing = Timing::new(
            Duration::from_nanos(config.cycle_period_ns),
            scan_timeout,
            scan_rt.fifo_priority.is_some(),
        )?;
        #[cfg(all(feature = "ethercat", target_os = "linux"))]
        let interface = config.interface.clone();
        Ok(Self {
            timing,
            errors: ErrorLimit::new(config.max_wkc_errors),
            config,
            terminals,
            scan_rt,
            status: BusStatus::default(),
            operational: false,
            sends_zeros: true,
            dc_pi: DcClockPi::new(period_ns, period_ns / 2),
            last_sync_offset: ClockSyncOffset { adjust_ns: 0 },
            #[cfg(all(feature = "ethercat", target_os = "linux"))]
            open: Some(Box::new(move || link::open_interface(&interface))),
            #[cfg(all(feature = "ethercat", target_os = "linux"))]
            live: None,
        })
    }

    #[cfg(all(feature = "ethercat", target_os = "linux"))]
    fn start(&mut self) -> Result<(), PlcError> {
        self.status.set_start_problem(None);
        if self.live.is_none() {
            let open = self.open.take().ok_or(PlcError::InvalidState)?;
            let live = live::Live::new(open, self.tx_rx_settings()).map_err(|e| {
                self.status.set_start_problem(Some(e.to_string()));
                PlcError::FieldbusNotInitialized
            })?;
            self.live = Some(live);
        }
        let live = self.live.as_mut().ok_or(PlcError::InvalidState)?;
        let start = live::Start {
            config: &self.config,
            terminals: &self.terminals,
            timing: &self.timing,
            status: &self.status,
        };
        live.bring_up(&start, &mut self.dc_pi)
    }

    pub fn config(&self) -> &EtherCatConfig {
        &self.config
    }

    pub fn status(&self) -> BusStatus {
        self.status.clone()
    }

    /// For the thread that moves the frames: just above the scan, or no real time at all when the
    /// scan has none.
    pub fn tx_rx_settings(&self) -> RtConfig {
        RtConfig {
            cpu_core: self.config.tx_rx_cpu_core,
            fifo_priority: self.scan_rt.fifo_priority.map(|p| (p + 5).min(99)),
            lock_memory: self.scan_rt.lock_memory,
            prefault_stack_bytes: 64 * 1024,
        }
    }

    pub fn dc_phase_error_ns(&self) -> i64 {
        self.dc_pi.last_phase_error_ns()
    }
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize, const AXES: usize>
    Fieldbus<DI, DO, AI, AO, AXES> for EtherCatAdapter
{
    fn init(&mut self) -> Result<(), PlcError> {
        self.config.validate::<DI, DO, AI, AO, AXES>()?;

        #[cfg(all(feature = "ethercat", target_os = "linux"))]
        {
            self.start()?;
            self.operational = true;
            self.sends_zeros = true;
            self.errors.clear();
            Ok(())
        }

        #[cfg(not(all(feature = "ethercat", target_os = "linux")))]
        {
            Err(PlcError::FieldbusNotInitialized)
        }
    }

    fn read_inputs(
        &mut self,
        image: &mut ProcessImage<DI, DO, AI, AO, AXES>,
    ) -> Result<(), PlcError> {
        if !self.operational {
            return Err(PlcError::FieldbusNotInitialized);
        }

        #[cfg(all(feature = "ethercat", target_os = "linux"))]
        {
            let live = self.live.as_mut().ok_or(PlcError::FieldbusNotInitialized)?;
            let start = live::Start {
                config: &self.config,
                terminals: &self.terminals,
                timing: &self.timing,
                status: &self.status,
            };
            // After an error the scan keeps its own time.
            self.last_sync_offset = ClockSyncOffset { adjust_ns: 0 };
            self.last_sync_offset =
                live.exchange(&start, &mut self.dc_pi, &mut self.errors, image)?;
        }

        #[cfg(not(all(feature = "ethercat", target_os = "linux")))]
        let _ = image;

        if self.sends_zeros {
            self.status.set_outputs_off(true);
        }
        Ok(())
    }

    fn write_outputs(
        &mut self,
        image: &ProcessImage<DI, DO, AI, AO, AXES>,
    ) -> Result<(), PlcError> {
        if !self.operational {
            return Err(PlcError::FieldbusNotInitialized);
        }
        self.sends_zeros = outputs_are_off(image);
        if !self.sends_zeros {
            self.status.set_outputs_off(false);
        }

        #[cfg(all(feature = "ethercat", target_os = "linux"))]
        {
            let live = self.live.as_ref().ok_or(PlcError::FieldbusNotInitialized)?;
            live.pack_outputs(&self.config, image)
        }

        #[cfg(not(all(feature = "ethercat", target_os = "linux")))]
        Ok(())
    }

    fn clock_sync_offset(&self) -> ClockSyncOffset {
        self.last_sync_offset
    }

    fn safe_stop(&mut self) {
        self.operational = false;
        self.errors.clear();
        self.last_sync_offset = ClockSyncOffset { adjust_ns: 0 };

        #[cfg(all(feature = "ethercat", target_os = "linux"))]
        if self.live.as_mut().is_some_and(live::Live::stop) {
            self.status.set_outputs_off(true);
        }
    }

    fn is_operational(&self) -> bool {
        self.operational
    }

    fn name(&self) -> &str {
        "ethercat"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AnalogChannelFormat;

    #[test]
    fn beckhoff_el3004_and_el4004_analog_pdo_pack_unpack() {
        // EL3004 standard TxPDO: 4 channels x [status: u16 LE, value: i16 LE] = 16 bytes
        let mut raw_in = [0u8; 16];
        let vals_in: [i16; 4] = [13_926, -1_250, 27_648, 0];
        for (ch, &v) in vals_in.iter().enumerate() {
            raw_in[ch * 4..ch * 4 + 2].copy_from_slice(&0x0000u16.to_le_bytes()); // status OK
            raw_in[ch * 4 + 2..ch * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }

        let map = AnalogSlaveMapping {
            position: 3,
            ai_offset: 0,
            ai_channels: 4,
            ai_format: AnalogChannelFormat::StatusAndI16,
            aq_offset: 0,
            aq_channels: 4,
            aq_format: AnalogChannelFormat::CompactI16,
        };

        let mut ai = [0i32; 8];
        unpack_analog_inputs(&raw_in, &map, &mut ai);
        assert_eq!(&ai[0..4], &[13_926, -1_250, 27_648, 0]);

        // EL4004 RxPDO: 4 channels x [value: i16 LE] = 8 bytes (clamps out-of-range i32 safely)
        let aq = [27_648, -500, 99_999, -99_999, 0, 0, 0, 0];
        let mut raw_out = [0u8; 8];
        pack_analog_outputs(&aq, &map, &mut raw_out);
        assert_eq!(i16::from_le_bytes([raw_out[0], raw_out[1]]), 27_648);
        assert_eq!(i16::from_le_bytes([raw_out[2], raw_out[3]]), -500);
        assert_eq!(i16::from_le_bytes([raw_out[4], raw_out[5]]), i16::MAX);
        assert_eq!(i16::from_le_bytes([raw_out[6], raw_out[7]]), i16::MIN);
    }

    #[test]
    fn beckhoff_el5101_and_el5001_encoder_pdo_pack_unpack() {
        let map5101 = EncoderSlaveMapping {
            position: 4,
            encoder_index: 0,
            format: EncoderFormat::BeckhoffEl5101,
        };
        let mut raw_in = [0u8; 10];
        raw_in[0..2].copy_from_slice(&0x0001u16.to_le_bytes()); // latch valid, no error
        raw_in[2..6].copy_from_slice(&123_456i32.to_le_bytes());
        raw_in[6..10].copy_from_slice(&120_000i32.to_le_bytes());
        let enc = unpack_encoder_input(&raw_in, &map5101);
        assert_eq!(enc.position, 123_456);
        assert_eq!(enc.latch_value, 120_000);
        assert!(!enc.error);

        let cmd = EncoderCommand {
            set_counter: true,
            enable_latch_c: true,
            enable_latch_ext_pos: false,
            set_value: 50_000,
        };
        let mut raw_out = [0u8; 6];
        pack_encoder_output(&cmd, &map5101, &mut raw_out);
        assert_eq!(u16::from_le_bytes([raw_out[0], raw_out[1]]), 0x0005);
        assert_eq!(
            i32::from_le_bytes([raw_out[2], raw_out[3], raw_out[4], raw_out[5]]),
            50_000
        );

        let map5001 = EncoderSlaveMapping {
            position: 5,
            encoder_index: 1,
            format: EncoderFormat::BeckhoffEl5001,
        };
        let mut ssi_in = [0u8; 6];
        ssi_in[0..2].copy_from_slice(&0x0001u16.to_le_bytes()); // SSI data error bit
        ssi_in[2..6].copy_from_slice(&88_888i32.to_le_bytes());
        let ssi = unpack_encoder_input(&ssi_in, &map5001);
        assert_eq!(ssi.position, 88_888);
        assert!(ssi.error);
    }

    #[test]
    fn decode_beckhoff_analog_status_bits() {
        use plc_core::IoQuality;

        let ok = decode_beckhoff_analog_status(0x0000);
        assert_eq!(ok, ChannelStatus::default());
        assert!(ok.is_good());
        assert_eq!(ok.quality(), IoQuality::Good);

        let under = decode_beckhoff_analog_status(0x0001);
        assert_eq!(under.raw, 0x0001);
        assert!(under.underrange);
        assert!(!under.overrange);
        assert!(!under.error);
        assert_eq!(under.quality(), IoQuality::Uncertain);

        let over = decode_beckhoff_analog_status(0x0002);
        assert_eq!(over.raw, 0x0002);
        assert!(!over.underrange);
        assert!(over.overrange);
        assert!(!over.error);
        assert_eq!(over.quality(), IoQuality::Uncertain);

        let wire_break = decode_beckhoff_analog_status(0x0040);
        assert_eq!(wire_break.raw, 0x0040);
        assert!(!wire_break.underrange);
        assert!(!wire_break.overrange);
        assert!(wire_break.error);
        assert_eq!(wire_break.quality(), IoQuality::Bad);

        let txpdo_invalid = decode_beckhoff_analog_status(0x4000);
        assert_eq!(txpdo_invalid.raw, 0x4000);
        assert!(txpdo_invalid.error);
        assert_eq!(txpdo_invalid.quality(), IoQuality::Bad);

        let combined = decode_beckhoff_analog_status(0x4043);
        assert_eq!(combined.raw, 0x4043);
        assert!(combined.underrange);
        assert!(combined.overrange);
        assert!(combined.error);
        assert_eq!(combined.quality(), IoQuality::Bad);
    }

    #[test]
    fn unpack_analog_inputs_with_status_decodes_status_and_compact() {
        let mut raw_in = [0u8; 16];
        let entries: [(u16, i16); 4] = [
            (0x0000, 1000),   // healthy
            (0x0001, -32768), // under-range
            (0x0002, 32767),  // over-range
            (0x0042, 32767),  // over-range + wire break
        ];
        for (ch, &(st, val)) in entries.iter().enumerate() {
            raw_in[ch * 4..ch * 4 + 2].copy_from_slice(&st.to_le_bytes());
            raw_in[ch * 4 + 2..ch * 4 + 4].copy_from_slice(&val.to_le_bytes());
        }

        let map = AnalogSlaveMapping {
            position: 3,
            ai_offset: 1,
            ai_channels: 4,
            ai_format: AnalogChannelFormat::StatusAndI16,
            aq_offset: 0,
            aq_channels: 0,
            aq_format: AnalogChannelFormat::CompactI16,
        };

        let mut ai = [0i32; 8];
        let mut status = [ChannelStatus::default(); 8];
        unpack_analog_inputs_with_status(&raw_in, &map, &mut ai, &mut status);

        assert_eq!(&ai[1..5], &[1000, -32768, 32767, 32767]);
        assert!(status[1].is_good());
        assert!(status[2].underrange && !status[2].error);
        assert!(status[3].overrange && !status[3].error);
        assert!(status[4].overrange && status[4].error);

        // Compact format clears channel status to default (good).
        let compact_map = AnalogSlaveMapping {
            ai_format: AnalogChannelFormat::CompactI16,
            ai_offset: 0,
            ai_channels: 2,
            ..map
        };
        let mut compact_raw = [0u8; 4];
        compact_raw[0..2].copy_from_slice(&500i16.to_le_bytes());
        compact_raw[2..4].copy_from_slice(&(-250i16).to_le_bytes());
        status[0] = ChannelStatus {
            raw: 0x0040,
            error: true,
            ..ChannelStatus::default()
        };
        unpack_analog_inputs_with_status(&compact_raw, &compact_map, &mut ai, &mut status);
        assert_eq!(&ai[0..2], &[500, -250]);
        assert_eq!(status[0], ChannelStatus::default());
        assert_eq!(status[1], ChannelStatus::default());
    }

    #[test]
    fn the_frame_thread_is_real_time_only_when_the_scan_is() {
        let settings = |scan_rt| {
            let config = EtherCatConfig {
                interface: "eth0".to_string(),
                tx_rx_cpu_core: None,
                cycle_period_ns: 1_000_000,
                max_wkc_errors: 3,
                io_slaves: Vec::new(),
                analog_slaves: Vec::new(),
                encoder_slaves: Vec::new(),
                drives: Vec::new(),
            };
            let timeout = Duration::from_millis(20);
            let bus = EtherCatAdapter::new(config, Vec::new(), scan_rt, timeout).unwrap();
            bus.tx_rx_settings()
        };
        let real_time = settings(RtConfig::default());
        assert_eq!(real_time.fifo_priority, Some(85));
        assert!(real_time.lock_memory);
        let without = settings(RtConfig {
            fifo_priority: None,
            lock_memory: false,
            ..RtConfig::default()
        });
        assert_eq!(without.fifo_priority, None);
        assert!(!without.lock_memory);
    }
}
