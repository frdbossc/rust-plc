//! The EtherCAT line, driven by ethercrab.

use std::io;
use std::task::Waker;
use std::thread;
use std::time::{Duration, Instant};

use ethercrab::std::ethercat_now;
use ethercrab::subdevice_group::{DcConfiguration, HasDc, NoDc, Op};
use ethercrab::{
    DcSync, MainDevice, MainDeviceConfig, PduStorage, RegisterAddress, SubDevice, SubDeviceGroup,
    SubDeviceRef, Timeouts,
};
use futures_lite::future::block_on;
use plc_core::{ClockSyncOffset, PlcError, ProcessImage};
use plc_rt::{ErrorLimit, RtConfig};

use super::link::{waker_of_this_thread, Link, Open};
use super::timing::{Timing, SM_WATCHDOG_DIVIDER};
use crate::config::EtherCatConfig;
use crate::dc_sync::DcClockPi;
use crate::line_check::{
    check_identities, check_positions, check_process_data, expected_wkc, FoundDevice, Identity,
    Terminal,
};
use crate::pdo::{pack_cia402_rx_pdo, unpack_cia402_tx_pdo, CIA402_RX_PDO_LEN, CIA402_TX_PDO_LEN};
use crate::status::BusStatus;

const MAX_SUBDEVICES: usize = 32;
const MAX_PDU_DATA: usize = PduStorage::element_size(1100);
const MAX_FRAMES: usize = 32;
const MAX_PDI_LEN: usize = 256;
const OPEN_LIMIT: Duration = Duration::from_secs(1);
/// For all devices to reach OP.
const OP_LIMIT: Duration = Duration::from_secs(5);
const NO_OP: &str = "not every device goes to the state OP";
const SYNC_MANAGERS: u8 = 8;

type Storage = PduStorage<MAX_FRAMES, MAX_PDU_DATA>;

enum ActiveGroup {
    FreeRun(SubDeviceGroup<MAX_SUBDEVICES, MAX_PDI_LEN, ethercrab::DefaultLock, Op, NoDc>),
    Dc(SubDeviceGroup<MAX_SUBDEVICES, MAX_PDI_LEN, ethercrab::DefaultLock, Op, HasDc>),
}

/// What stays between two starts of the bus. ethercrab can set up a line any number of times with
/// the same main device, as long as the thread that moves the frames lives.
pub struct Live {
    main_device: &'static MainDevice<'static>,
    link: Link,
    group: Option<ActiveGroup>,
    /// Expected LRW working counter for the active group.
    expected_wkc: u16,
    /// Of the scan thread. `None` before its first scan after a start.
    waker: Option<Waker>,
}

/// What the start of the line needs to know.
pub struct Start<'a> {
    pub config: &'a EtherCatConfig,
    pub terminals: &'a [Terminal],
    pub timing: &'a Timing,
    pub status: &'a BusStatus,
}

impl Live {
    /// About 40 KiB of this are never given back, so make one per process.
    pub fn new(open: Open, tx_rx: RtConfig) -> io::Result<Self> {
        let storage: &'static Storage = Box::leak(Box::new(PduStorage::new()));
        let (tx, rx, pdu_loop) = storage
            .try_split()
            .map_err(|()| io::Error::other("the frame storage is in use"))?;
        let timeouts = Timeouts {
            wait_loop_delay: Duration::from_millis(2),
            state_transition: Duration::from_secs(10),
            mailbox_response: Duration::from_millis(1000),
            // For the start and the stop. In a scan `Timing::frame_timeout` counts.
            pdu: Duration::from_millis(100),
            ..Timeouts::default()
        };
        let config = MainDeviceConfig {
            dc_static_sync_iterations: 5_000,
            ..MainDeviceConfig::default()
        };
        let main_device = MainDevice::new(pdu_loop, timeouts, config);
        Ok(Self {
            main_device: Box::leak(Box::new(main_device)),
            link: Link::start(open, tx, rx, tx_rx)?,
            group: None,
            expected_wkc: 0,
            waker: None,
        })
    }

    /// Sets up the line from zero: the outputs of all devices go off first.
    pub fn bring_up(&mut self, start: &Start, dc_pi: &mut DcClockPi) -> Result<(), PlcError> {
        self.group = None;
        self.waker = None;
        self.expected_wkc = 0;
        let interface = &start.config.interface;
        let problem = |text: String| start.status.set_start_problem(Some(text));
        if let Err(e) = self.link.wait_until_open(OPEN_LIMIT) {
            problem(format!("EtherCAT on {interface}: {e}"));
            return Err(PlcError::FieldbusNotInitialized);
        }
        let (group, expected_wkc) = bring_up(self.main_device, start, dc_pi)?;
        self.group = Some(group);
        self.expected_wkc = expected_wkc;
        Ok(())
    }
}

fn check_configured_identity(
    slot: u32,
    found_name: &str,
    found: Identity,
    vendor_id: Option<u32>,
    product_code: Option<u32>,
) -> Result<(), String> {
    let mut diffs = Vec::new();
    if let Some(expected) = vendor_id {
        if found.vendor_id != expected {
            diffs.push(format!(
                "vendor 0x{:08X} != expected 0x{:08X}",
                found.vendor_id, expected
            ));
        }
    }
    if let Some(expected) = product_code {
        if found.product_code != expected {
            diffs.push(format!(
                "product 0x{:08X} != expected 0x{:08X}",
                found.product_code, expected
            ));
        }
    }
    if diffs.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "slot {slot}: {} (found {found_name:?})",
            diffs.join(", ")
        ))
    }
}

fn bring_up(
    md: &'static MainDevice<'static>,
    start: &Start,
    dc_pi: &mut DcClockPi,
) -> Result<(ActiveGroup, u16), PlcError> {
    let Start {
        config,
        terminals,
        timing,
        status,
    } = *start;
    let problem = |text: String| status.set_start_problem(Some(text));
    let refused = |text: String| {
        problem(text);
        PlcError::InvalidConfig
    };

    block_on(async {
        let mut group = md
            .init_single_group::<MAX_SUBDEVICES, MAX_PDI_LEN>(ethercat_now)
            .await
            .map_err(|e| {
                problem(format!("EtherCAT on {}: {e}", config.interface));
                PlcError::FieldbusNotInitialized
            })?;
        check_positions(terminals, group.len()).map_err(refused)?;
        let pre_op_found: Vec<FoundDevice> = group
            .iter(md)
            .map(|sd| {
                let id = sd.identity();
                FoundDevice {
                    name: sd.name().to_string(),
                    identity: Identity {
                        vendor_id: id.vendor_id,
                        product_code: id.product_id,
                        revision: id.revision,
                    },
                    inputs: 0,
                    outputs: 0,
                }
            })
            .collect();
        check_identities(terminals, &pre_op_found).map_err(refused)?;

        // Verify topology and apply PRE-OP SDO / DC settings.
        for io_map in &config.io_slaves {
            let pos = usize::from(io_map.position);
            let sd = group.subdevice(md, pos).map_err(|_| {
                refused(format!(
                    "slot {}: there is no device here. The line has {}",
                    pos + 1,
                    group.len()
                ))
            })?;
            let id = sd.identity();
            check_configured_identity(
                u32::from(io_map.position) + 1,
                sd.name(),
                Identity {
                    vendor_id: id.vendor_id,
                    product_code: id.product_id,
                    revision: id.revision,
                },
                io_map.vendor_id,
                io_map.product_code,
            )
            .map_err(refused)?;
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
            check_configured_identity(
                u32::from(drv.position) + 1,
                sd.name(),
                Identity {
                    vendor_id: id.vendor_id,
                    product_code: id.product_id,
                    revision: id.revision,
                },
                drv.vendor_id,
                drv.product_code,
            )
            .map_err(refused)?;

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
            .map(|sd| {
                let id = sd.identity();
                FoundDevice {
                    name: sd.name().to_string(),
                    identity: Identity {
                        vendor_id: id.vendor_id,
                        product_code: id.product_id,
                        revision: id.revision,
                    },
                    inputs: sd.inputs_raw().len(),
                    outputs: sd.outputs_raw().len(),
                }
            })
            .collect();
        check_identities(terminals, &found).map_err(refused)?;
        check_process_data(config, terminals, &found).map_err(refused)?;
        let wkc = expected_wkc(&found);
        status.set_expected_wkc(wkc);
        for (sd, terminal) in group.iter(md).zip(terminals) {
            if !sd.outputs_raw().is_empty() {
                set_watchdog(&sd, terminal, timing, status)
                    .await
                    .map_err(refused)?;
            }
        }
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

            let deadline = Instant::now() + OP_LIMIT;
            loop {
                let resp = group
                    .tx_rx_dc(md)
                    .await
                    .map_err(|_| PlcError::FieldbusFault)?;
                if resp.all_op() {
                    break;
                }
                if Instant::now() > deadline {
                    problem(NO_OP.to_string());
                    return Err(PlcError::FieldbusFault);
                }
                thread::sleep(resp.extra.next_cycle_wait.min(period));
            }

            Ok((ActiveGroup::Dc(group), wkc))
        } else {
            // Frames must go on from SAFE-OP to the first scan: many devices only go to OP when
            // they get data, and their watchdog runs from there on.
            let period = Duration::from_nanos(config.cycle_period_ns);
            let group = group
                .into_safe_op(md)
                .await
                .map_err(|_| PlcError::FieldbusFault)?;
            let _ = group.tx_rx(md).await;
            let group = group
                .request_into_op(md)
                .await
                .map_err(|_| PlcError::FieldbusFault)?;
            let deadline = Instant::now() + OP_LIMIT;
            // One frame may get lost here too.
            while !group.tx_rx(md).await.is_ok_and(|r| r.all_op()) {
                if Instant::now() > deadline {
                    problem(NO_OP.to_string());
                    return Err(PlcError::FieldbusFault);
                }
                thread::sleep(period);
            }
            Ok((ActiveGroup::FreeRun(group), wkc))
        }
    })
}

impl Live {
    /// One frame. An error leaves the image as it is.
    pub fn exchange<
        const DI: usize,
        const DO: usize,
        const AI: usize,
        const AO: usize,
        const AXES: usize,
    >(
        &mut self,
        start: &Start,
        dc_pi: &mut DcClockPi,
        errors: &mut ErrorLimit,
        image: &mut ProcessImage<DI, DO, AI, AO, AXES>,
    ) -> Result<ClockSyncOffset, PlcError> {
        let active = self
            .group
            .as_ref()
            .ok_or(PlcError::FieldbusNotInitialized)?;
        let md = self.main_device;
        // Made in the first scan only.
        let waker = self.waker.get_or_insert_with(waker_of_this_thread);
        let deadline = Instant::now() + start.timing.frame_timeout;
        let answer = match active {
            ActiveGroup::FreeRun(group) => self
                .link
                .block_on_until(waker, deadline, group.tx_rx(md))
                .and_then(Result::ok)
                .map(|r| (r.working_counter, r.all_op(), ClockSyncOffset::default())),
            ActiveGroup::Dc(group) => self
                .link
                .block_on_until(waker, deadline, group.tx_rx_dc(md))
                .and_then(Result::ok)
                .map(|r| {
                    let adjust = dc_pi.update(r.extra.cycle_start_offset.as_nanos() as u64);
                    (r.working_counter, r.all_op(), adjust)
                }),
        };
        match answer {
            None => start.status.count_lost_frame(),
            Some((wkc, _, _)) => {
                start.status.record_wkc(wkc);
                if wkc != self.expected_wkc {
                    start.status.count_wkc_mismatch();
                }
            }
        }
        let sync_offset = match answer {
            Some((wkc, true, adjust)) if wkc == self.expected_wkc => adjust,
            // The image keeps the last inputs.
            _ if errors.add() => return Err(PlcError::CommunicationLost),
            _ => return Err(PlcError::FieldbusFault),
        };
        errors.clear();
        unpack(active, md, start.config, image)?;
        Ok(sync_offset)
    }

    pub fn pack_outputs<
        const DI: usize,
        const DO: usize,
        const AI: usize,
        const AO: usize,
        const AXES: usize,
    >(
        &self,
        config: &EtherCatConfig,
        image: &ProcessImage<DI, DO, AI, AO, AXES>,
    ) -> Result<(), PlcError> {
        let active = self
            .group
            .as_ref()
            .ok_or(PlcError::FieldbusNotInitialized)?;
        pack_outputs(active, self.main_device, config, image)
    }

    /// True when all devices have confirmed SAFE-OP, in which their outputs are off.
    pub fn stop(&mut self) -> bool {
        self.expected_wkc = 0;
        let group = self.group.take();
        group.is_some_and(|group| shutdown_group(self.main_device, group))
    }
}

/// Copies the inputs of the last frame.
fn unpack<const DI: usize, const DO: usize, const AI: usize, const AO: usize, const AXES: usize>(
    active: &ActiveGroup,
    md: &MainDevice<'_>,
    config: &EtherCatConfig,
    image: &mut ProcessImage<DI, DO, AI, AO, AXES>,
) -> Result<(), PlcError> {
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
            super::unpack_analog_inputs_with_status(raw, an, &mut image.ai, &mut image.ai_status);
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

    Ok(())
}

fn pack_outputs<
    const DI: usize,
    const DO: usize,
    const AI: usize,
    const AO: usize,
    const AXES: usize,
>(
    active: &ActiveGroup,
    md: &MainDevice<'_>,
    config: &EtherCatConfig,
    image: &ProcessImage<DI, DO, AI, AO, AXES>,
) -> Result<(), PlcError> {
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

fn shutdown_group(md: &'static MainDevice<'static>, active: ActiveGroup) -> bool {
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
}

/// Lets the device turn its outputs off by itself when no frames come for `Timing::sm_watchdog`.
/// The error is for the user.
async fn set_watchdog<S>(
    device: &SubDeviceRef<'_, S>,
    terminal: &Terminal,
    timing: &Timing,
    status: &BusStatus,
) -> Result<(), String>
where
    S: std::ops::Deref<Target = SubDevice>,
{
    let name = format!("slot {} ({})", terminal.slot, terminal.name);
    let failed = |e| format!("{name}: cannot set its watchdog: {e}");
    let registers = [
        (RegisterAddress::WatchdogDivider, SM_WATCHDOG_DIVIDER),
        (RegisterAddress::SyncManagerWatchdog, timing.sm_watchdog),
    ];
    for (register, value) in registers {
        let register = u16::from(register);
        device
            .register_write(register, value)
            .await
            .map_err(failed)?;
        let is: u16 = device.register_read(register).await.map_err(failed)?;
        if is != value {
            return Err(format!(
                "{name}: its watchdog can't be set. Register 0x{register:04X} is {is}, not {value}"
            ));
        }
    }

    // The watchdog only acts on a sync manager for outputs that has it enabled. That is part of
    // the description in the device.
    let mut is_watched = false;
    for index in 0..SYNC_MANAGERS {
        let address = u16::from(RegisterAddress::sync_manager(index));
        let manager: [u8; 8] = device.register_read(address).await.map_err(failed)?;
        let (control, is_active) = (manager[4], manager[6] & 1 != 0);
        let is_for_outputs = control & 0b1111 == 0b0100; // process data, written by us
        is_watched |= is_active && is_for_outputs && control & 0b100_0000 != 0;
    }
    if !is_watched {
        status.warn(format!(
            "{name} has no watchdog for its outputs. They stay as they are when the PLC fails"
        ));
    }
    Ok(())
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
