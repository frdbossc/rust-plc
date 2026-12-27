//! Pure-Rust EtherCAT MainDevice driver powered by `ethercrab` + Linux `io_uring`.
//!
//! Compile with `--features ethercat` on Linux to activate physical `AF_PACKET`
//! `io_uring` frame exchange, CoE SDO CiA 402 PDO configuration, Distributed
//! Clocks (`DC SYNC0`) system-time alignment, and PI phase-lock steering.

use plc_core::{ClockSyncOffset, EncoderCommand, EncoderInput, Fieldbus, PlcError, ProcessImage};
use plc_rt::{ErrorLimit, RtConfig};

use crate::config::{AnalogSlaveMapping, EncoderFormat, EncoderSlaveMapping, EtherCatConfig};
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

#[cfg(all(feature = "ethercat", target_os = "linux"))]
mod live {
    use core::sync::atomic::{AtomicBool, Ordering};
    use std::sync::OnceLock;
    use std::thread;
    use std::time::{Duration, Instant};

    use ethercrab::std::{ethercat_now, tx_rx_task_io_uring};
    use ethercrab::subdevice_group::{DcConfiguration, HasDc, NoDc, Op};
    use ethercrab::{
        DcSync, MainDevice, MainDeviceConfig, PduStorage, RegisterAddress, SubDevice,
        SubDeviceGroup, SubDeviceRef, Timeouts,
    };
    use futures_lite::future::block_on;
    use plc_core::{PlcError, ProcessImage};
    use plc_rt::{apply_rt_settings, ErrorLimit, RtConfig};

    use crate::config::EtherCatConfig;
    use crate::dc_sync::DcClockPi;
    use crate::line_check::{check_positions, check_process_data, FoundDevice, Terminal};
    use crate::pdo::{
        pack_cia402_rx_pdo, unpack_cia402_tx_pdo, CIA402_RX_PDO_LEN, CIA402_TX_PDO_LEN,
    };
    use crate::status::BusStatus;

    pub const MAX_SUBDEVICES: usize = 32;
    pub const MAX_PDU_DATA: usize = PduStorage::element_size(1100);
    pub const MAX_FRAMES: usize = 32;
    pub const MAX_PDI_LEN: usize = 256;

    static PDU_STORAGE: PduStorage<MAX_FRAMES, MAX_PDU_DATA> = PduStorage::new();
    static STORAGE_CLAIMED: AtomicBool = AtomicBool::new(false);
    static MAIN_DEVICE: OnceLock<MainDevice<'static>> = OnceLock::new();

    pub enum ActiveGroup {
        FreeRun(SubDeviceGroup<MAX_SUBDEVICES, MAX_PDI_LEN, ethercrab::DefaultLock, Op, NoDc>),
        Dc(SubDeviceGroup<MAX_SUBDEVICES, MAX_PDI_LEN, ethercrab::DefaultLock, Op, HasDc>),
    }

    pub fn bring_up(
        config: &EtherCatConfig,
        terminals: &[Terminal],
        tx_rx: RtConfig,
        dc_pi: &mut DcClockPi,
        status: &BusStatus,
    ) -> Result<ActiveGroup, PlcError> {
        let problem = |text: String| status.set_start_problem(Some(text));
        let refused = |text: String| {
            problem(text);
            PlcError::InvalidConfig
        };
        if STORAGE_CLAIMED.swap(true, Ordering::AcqRel) {
            // Reuse MAIN_DEVICE if already initialized in this process.
            if MAIN_DEVICE.get().is_none() {
                return Err(PlcError::InvalidState);
            }
        } else {
            let (tx, rx, pdu_loop) = PDU_STORAGE
                .try_split()
                .map_err(|_| PlcError::InvalidState)?;

            let iface = config.interface.clone();
            thread::Builder::new()
                .name("ecat-io-uring".into())
                .spawn(move || {
                    let _ = apply_rt_settings(&tx_rx);
                    let _ = tx_rx_task_io_uring(&iface, tx, rx);
                })
                .map_err(|_| PlcError::FieldbusFault)?;

            // Allow raw socket & io_uring ring to come up.
            thread::sleep(Duration::from_millis(100));

            let md = MainDevice::new(
                pdu_loop,
                Timeouts {
                    wait_loop_delay: Duration::from_millis(2),
                    state_transition: Duration::from_secs(10),
                    mailbox_response: Duration::from_millis(1000),
                    pdu: Duration::from_millis(100),
                    ..Timeouts::default()
                },
                MainDeviceConfig {
                    dc_static_sync_iterations: 5_000,
                    ..MainDeviceConfig::default()
                },
            );
            let _ = MAIN_DEVICE.set(md);
        }

        let md = MAIN_DEVICE.get().ok_or(PlcError::InvalidState)?;

        block_on(async {
            let mut group = md
                .init_single_group::<MAX_SUBDEVICES, MAX_PDI_LEN>(ethercat_now)
                .await
                .map_err(|e| {
                    problem(format!("EtherCAT on {}: {e}", config.interface));
                    PlcError::FieldbusNotInitialized
                })?;
            check_positions(terminals, group.len()).map_err(refused)?;

            // Verify topology and apply PRE-OP SDO / DC settings.
            for io_map in &config.io_slaves {
                let sd = group
                    .subdevice(md, usize::from(io_map.position))
                    .map_err(|_| PlcError::InvalidConfig)?;
                let id = sd.identity();
                if let Some(v) = io_map.vendor_id {
                    if id.vendor_id != v {
                        return Err(PlcError::InvalidConfig);
                    }
                }
                if let Some(p) = io_map.product_code {
                    if id.product_id != p {
                        return Err(PlcError::InvalidConfig);
                    }
                }
            }

            for (pos, mut sd) in group.iter_mut(md).enumerate() {
                let Some(drv) = config
                    .drives
                    .iter()
                    .find(|d| usize::from(d.position) == pos)
                else {
                    continue;
                };
                let id = sd.identity();
                if let Some(v) = drv.vendor_id {
                    if id.vendor_id != v {
                        return Err(PlcError::InvalidConfig);
                    }
                }
                if let Some(p) = drv.product_code {
                    if id.product_id != p {
                        return Err(PlcError::InvalidConfig);
                    }
                }

                if drv.configure_standard_pdos {
                    configure_drive(&sd).await.map_err(|e| {
                        let slot = drv.position + 1;
                        problem(format!("slot {slot}: cannot set up the drive: {e}"));
                        PlcError::FieldbusFault
                    })?;
                }

                if drv.use_dc_sync0 {
                    sd.set_dc_sync(DcSync::Sync0);
                }
            }

            dc_pi.reset();

            // From here on the length of the process data is known.
            let group = group
                .into_pre_op_pdi(md)
                .await
                .map_err(|_| PlcError::FieldbusFault)?;
            let found: Vec<FoundDevice> = group
                .iter(md)
                .map(|sd| FoundDevice {
                    name: sd.name().to_string(),
                    inputs: sd.inputs_raw().len(),
                    outputs: sd.outputs_raw().len(),
                })
                .collect();
            check_process_data(config, terminals, &found).map_err(refused)?;
            // All devices are in PRE-OP, which has no outputs, and the first outputs are zeros.
            status.set_outputs_off(true);

            if config.uses_dc_sync0() {
                // Dynamic DC clock alignment warmup (100 frames)
                for _ in 0..100 {
                    let _ = group.tx_rx_sync_system_time(md).await;
                    if let Ok(s) = group.subdevice(md, 0) {
                        let _ = s
                            .register_read::<u32>(RegisterAddress::DcSystemTimeDifference)
                            .await;
                    }
                }

                let period = Duration::from_nanos(config.cycle_period_ns);
                let group = group
                    .configure_dc_sync(
                        md,
                        DcConfiguration {
                            start_delay: Duration::from_millis(100),
                            sync0_period: period,
                            sync0_shift: period / 2,
                        },
                    )
                    .await
                    .map_err(|_| PlcError::FieldbusFault)?;

                let group = group
                    .into_safe_op(md)
                    .await
                    .map_err(|_| PlcError::FieldbusFault)?;

                // Must pump cyclic PDI frames while requesting OP so DC slaves don't SM-watchdog!
                let group = group
                    .request_into_op(md)
                    .await
                    .map_err(|_| PlcError::FieldbusFault)?;

                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    let resp = group
                        .tx_rx_dc(md)
                        .await
                        .map_err(|_| PlcError::FieldbusFault)?;
                    if resp.all_op() {
                        break;
                    }
                    if Instant::now() > deadline {
                        return Err(PlcError::FieldbusFault);
                    }
                    thread::sleep(resp.extra.next_cycle_wait.min(period));
                }

                Ok(ActiveGroup::Dc(group))
            } else {
                let group = group
                    .into_op(md)
                    .await
                    .map_err(|_| PlcError::FieldbusFault)?;
                Ok(ActiveGroup::FreeRun(group))
            }
        })
    }

    pub fn exchange_and_unpack<
        const DI: usize,
        const DO: usize,
        const AI: usize,
        const AO: usize,
        const AXES: usize,
    >(
        active: &ActiveGroup,
        config: &EtherCatConfig,
        dc_pi: &mut DcClockPi,
        errors: &mut ErrorLimit,
        image: &mut ProcessImage<DI, DO, AI, AO, AXES>,
    ) -> Result<plc_core::ClockSyncOffset, PlcError> {
        let md = MAIN_DEVICE.get().ok_or(PlcError::FieldbusNotInitialized)?;

        let (wkc, all_op, sync_offset) = match active {
            ActiveGroup::FreeRun(group) => match block_on(group.tx_rx(md)) {
                Ok(resp) => (
                    resp.working_counter,
                    resp.all_op(),
                    plc_core::ClockSyncOffset { adjust_ns: 0 },
                ),
                Err(_) => (0, false, plc_core::ClockSyncOffset { adjust_ns: 0 }),
            },
            ActiveGroup::Dc(group) => match block_on(group.tx_rx_dc(md)) {
                Ok(resp) => {
                    let adj = dc_pi.update(resp.extra.cycle_start_offset.as_nanos() as u64);
                    (resp.working_counter, resp.all_op(), adj)
                }
                Err(_) => (0, false, plc_core::ClockSyncOffset { adjust_ns: 0 }),
            },
        };

        if wkc == 0 || !all_op {
            // The image keeps the last inputs.
            return Err(if errors.add() {
                PlcError::CommunicationLost
            } else {
                PlcError::FieldbusFault
            });
        }
        errors.clear();

        // Unpack digital inputs & CiA 402 TxPDOs directly from PDI memory (zero heap allocation).
        for io_map in &config.io_slaves {
            if io_map.di_len == 0 {
                continue;
            }
            with_subdevice_inputs(active, md, usize::from(io_map.position), |raw| {
                let copy_len = io_map.di_len.min(raw.len());
                image.di.as_bytes_mut()[io_map.di_offset..io_map.di_offset + copy_len]
                    .copy_from_slice(&raw[..copy_len]);
            })?;
        }

        for an in &config.analog_slaves {
            if an.ai_channels == 0 {
                continue;
            }
            with_subdevice_inputs(active, md, usize::from(an.position), |raw| {
                super::unpack_analog_inputs(raw, an, &mut image.ai);
            })?;
        }

        for enc in &config.encoder_slaves {
            with_subdevice_inputs(active, md, usize::from(enc.position), |raw| {
                if enc.encoder_index < image.encoders_in.len() {
                    image.encoders_in[enc.encoder_index] = super::unpack_encoder_input(raw, enc);
                }
            })?;
        }

        for drv in &config.drives {
            with_subdevice_inputs(active, md, usize::from(drv.position), |raw| {
                if let Some(slice) = raw.get(..CIA402_TX_PDO_LEN) {
                    let mut buf = [0u8; CIA402_TX_PDO_LEN];
                    buf.copy_from_slice(slice);
                    image.axes_in[drv.axis_index] = unpack_cia402_tx_pdo(&buf);
                }
            })?;
        }

        Ok(sync_offset)
    }

    pub fn pack_outputs<
        const DI: usize,
        const DO: usize,
        const AI: usize,
        const AO: usize,
        const AXES: usize,
    >(
        active: &ActiveGroup,
        config: &EtherCatConfig,
        image: &ProcessImage<DI, DO, AI, AO, AXES>,
    ) -> Result<(), PlcError> {
        let md = MAIN_DEVICE.get().ok_or(PlcError::FieldbusNotInitialized)?;

        for io_map in &config.io_slaves {
            if io_map.dq_len == 0 {
                continue;
            }
            with_subdevice_outputs_mut(active, md, usize::from(io_map.position), |dst| {
                let copy_len = io_map.dq_len.min(dst.len());
                dst[..copy_len].copy_from_slice(
                    &image.dq.as_bytes()[io_map.dq_offset..io_map.dq_offset + copy_len],
                );
            })?;
        }

        for an in &config.analog_slaves {
            if an.aq_channels == 0 {
                continue;
            }
            with_subdevice_outputs_mut(active, md, usize::from(an.position), |dst| {
                super::pack_analog_outputs(&image.aq, an, dst);
            })?;
        }

        for enc in &config.encoder_slaves {
            if enc.format == crate::config::EncoderFormat::BeckhoffEl5001 {
                continue;
            }
            with_subdevice_outputs_mut(active, md, usize::from(enc.position), |dst| {
                if enc.encoder_index < image.encoders_out.len() {
                    super::pack_encoder_output(&image.encoders_out[enc.encoder_index], enc, dst);
                }
            })?;
        }

        for drv in &config.drives {
            let mut pdo = [0u8; CIA402_RX_PDO_LEN];
            pack_cia402_rx_pdo(&image.axes_out[drv.axis_index], &mut pdo);
            with_subdevice_outputs_mut(active, md, usize::from(drv.position), |dst| {
                if dst.len() >= CIA402_RX_PDO_LEN {
                    dst[..CIA402_RX_PDO_LEN].copy_from_slice(&pdo);
                }
            })?;
        }

        Ok(())
    }

    /// True when all devices have confirmed SAFE-OP, in which their outputs are off.
    pub fn shutdown_group(active: ActiveGroup) -> bool {
        MAIN_DEVICE.get().is_some_and(|md| {
            block_on(async {
                match active {
                    ActiveGroup::FreeRun(group) => {
                        for sd in group.iter(md) {
                            sd.outputs_raw_mut().fill(0);
                        }
                        let _ = group.tx_rx(md).await;
                        let Ok(group) = group.into_safe_op(md).await else {
                            return false;
                        };
                        if let Ok(group) = group.into_pre_op(md).await {
                            let _ = group.into_init(md).await;
                        }
                        true
                    }
                    ActiveGroup::Dc(group) => {
                        for sd in group.iter(md) {
                            sd.outputs_raw_mut().fill(0);
                        }
                        let _ = group.tx_rx_dc(md).await;
                        let Ok(group) = group.into_safe_op(md).await else {
                            return false;
                        };
                        if let Ok(group) = group.into_pre_op(md).await {
                            let _ = group.into_init(md).await;
                        }
                        true
                    }
                }
            })
        })
    }

    /// The standard CiA 402 process data: RxPDO 0x1600 and TxPDO 0x1A00.
    async fn configure_drive(
        drive: &SubDeviceRef<'_, &mut SubDevice>,
    ) -> Result<(), ethercrab::error::Error> {
        drive.sdo_write(0x1C12, 0, 0u8).await?;
        drive.sdo_write(0x1600, 0, 0u8).await?;
        let rx_entries: [u32; 5] = [
            0x6040_0010, // Controlword u16
            0x6060_0008, // Mode of op i8
            0x607A_0020, // Target pos i32
            0x60FF_0020, // Target vel i32
            0x6071_0010, // Target torque i16
        ];
        for (idx, &entry) in rx_entries.iter().enumerate() {
            drive.sdo_write(0x1600, (idx + 1) as u8, entry).await?;
        }
        drive.sdo_write(0x1600, 0, rx_entries.len() as u8).await?;
        drive.sdo_write_array(0x1C12, &[0x1600u16]).await?;

        drive.sdo_write(0x1C13, 0, 0u8).await?;
        drive.sdo_write(0x1A00, 0, 0u8).await?;
        let tx_entries: [u32; 6] = [
            0x6041_0010, // Statusword u16
            0x6061_0008, // Mode display i8
            0x6064_0020, // Actual pos i32
            0x606C_0020, // Actual vel i32
            0x6077_0010, // Actual torque i16
            0x603F_0010, // Error code u16
        ];
        for (idx, &entry) in tx_entries.iter().enumerate() {
            drive.sdo_write(0x1A00, (idx + 1) as u8, entry).await?;
        }
        drive.sdo_write(0x1A00, 0, tx_entries.len() as u8).await?;
        drive.sdo_write_array(0x1C13, &[0x1A00u16]).await
    }

    fn with_subdevice_inputs<F: FnOnce(&[u8])>(
        active: &ActiveGroup,
        md: &MainDevice<'_>,
        index: usize,
        f: F,
    ) -> Result<(), PlcError> {
        match active {
            ActiveGroup::FreeRun(g) => {
                let sd = g
                    .subdevice(md, index)
                    .map_err(|_| PlcError::FieldbusFault)?;
                let inp = sd.inputs_raw();
                f(&inp);
                Ok(())
            }
            ActiveGroup::Dc(g) => {
                let sd = g
                    .subdevice(md, index)
                    .map_err(|_| PlcError::FieldbusFault)?;
                let inp = sd.inputs_raw();
                f(&inp);
                Ok(())
            }
        }
    }

    fn with_subdevice_outputs_mut<F: FnOnce(&mut [u8])>(
        active: &ActiveGroup,
        md: &MainDevice<'_>,
        index: usize,
        f: F,
    ) -> Result<(), PlcError> {
        match active {
            ActiveGroup::FreeRun(g) => {
                let sd = g
                    .subdevice(md, index)
                    .map_err(|_| PlcError::FieldbusFault)?;
                let mut out = sd.outputs_raw_mut();
                f(&mut out);
                Ok(())
            }
            ActiveGroup::Dc(g) => {
                let sd = g
                    .subdevice(md, index)
                    .map_err(|_| PlcError::FieldbusFault)?;
                let mut out = sd.outputs_raw_mut();
                f(&mut out);
                Ok(())
            }
        }
    }
}

pub struct EtherCatAdapter {
    config: EtherCatConfig,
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
    #[cfg(all(feature = "ethercat", target_os = "linux"))]
    active_group: Option<live::ActiveGroup>,
}

impl EtherCatAdapter {
    /// `terminals` are all devices of the rack. `scan_rt` is what the scan thread uses.
    pub fn new(config: EtherCatConfig, terminals: Vec<Terminal>, scan_rt: RtConfig) -> Self {
        let period_ns = config.cycle_period_ns.max(100_000);
        Self {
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
            active_group: None,
        }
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
            self.status.set_start_problem(None);
            let group = live::bring_up(
                &self.config,
                &self.terminals,
                self.tx_rx_settings(),
                &mut self.dc_pi,
                &self.status,
            )?;
            self.active_group = Some(group);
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
            let group = self
                .active_group
                .as_ref()
                .ok_or(PlcError::FieldbusNotInitialized)?;
            // After an error the scan keeps its own time.
            self.last_sync_offset = ClockSyncOffset { adjust_ns: 0 };
            self.last_sync_offset = live::exchange_and_unpack(
                group,
                &self.config,
                &mut self.dc_pi,
                &mut self.errors,
                image,
            )?;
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
            let group = self
                .active_group
                .as_ref()
                .ok_or(PlcError::FieldbusNotInitialized)?;
            live::pack_outputs(group, &self.config, image)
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
        if let Some(group) = self.active_group.take() {
            if live::shutdown_group(group) {
                self.status.set_outputs_off(true);
            }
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
            EtherCatAdapter::new(config, Vec::new(), scan_rt).tx_rx_settings()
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
