//! Chooses and makes the fieldbus.

use std::net::SocketAddr;
use std::time::Duration;

use clap::ValueEnum;
use plc_core::Fieldbus;
use plc_fieldbus::{BusStatus, EtherCatAdapter, ModbusTcpFieldbus, Terminal};
use plc_project::MachineConfig;
use plc_rt::RtConfig;
use plc_sim::{SimInputs, SimulatedFieldbus};

use crate::exclusive::Exclusive;
use crate::rack::{EtherCatSettings, Rack};
use crate::{AI_CHANNELS, AQ_CHANNELS, AXES, DI_BYTES, DQ_BYTES};

pub type Bus =
    Box<dyn Fieldbus<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS, AXES> + Send + 'static>;

#[derive(Copy, Clone, Debug, PartialEq, Eq, ValueEnum)]
#[value(rename_all = "lower")]
pub enum BusKind {
    Sim,
    EtherCat,
    Modbus,
}

impl BusKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            BusKind::Sim => "sim",
            BusKind::EtherCat => "ethercat",
            BusKind::Modbus => "modbus",
        }
    }

    fn of_project(config: &MachineConfig) -> Result<BusKind, String> {
        [BusKind::Sim, BusKind::EtherCat, BusKind::Modbus]
            .into_iter()
            .find(|kind| kind.as_str() == config.plc.fieldbus)
            .ok_or_else(|| format!("machine.toml: unknown fieldbus {:?}", config.plc.fieldbus))
    }
}

/// What the command line can change.
#[derive(Clone, Debug)]
pub struct BusOptions {
    /// `None`: as in the project.
    pub kind: Option<BusKind>,
    pub interface: Option<String>,
    pub modbus_addr: Option<String>,
    pub max_bus_errors: u32,
    pub tx_rx_cpu_core: Option<usize>,
}

pub struct OpenBus {
    pub bus: Bus,
    pub kind: BusKind,
    /// Only with the simulator.
    pub sim: Option<SimInputs>,
    /// Not with the simulator.
    pub status: Option<BusStatus>,
    /// Keeps other PLCs off this bus.
    pub lock: Option<Exclusive>,
}

/// What the bus must know about the scan.
#[derive(Clone, Debug)]
pub struct ScanSettings {
    pub period: Duration,
    /// The watchdog of the scan. Outputs must not stay on longer without a scan.
    pub watchdog_timeout: Duration,
    pub rt: RtConfig,
}

/// Checks the rack, also when the simulator is used, so mistakes in it show up early. Nothing is
/// sent on the bus yet.
pub fn open(
    config: &MachineConfig,
    options: &BusOptions,
    scan: &ScanSettings,
) -> Result<OpenBus, String> {
    let rack = Rack::new(&config.slots)?;
    let kind = options
        .kind
        .map_or_else(|| BusKind::of_project(config), Ok)?;
    Ok(match kind {
        BusKind::Sim => {
            let bus = SimulatedFieldbus::new(scan.period);
            OpenBus {
                kind,
                sim: Some(bus.inputs()),
                status: None,
                lock: None,
                bus: Box::new(bus),
            }
        }
        BusKind::EtherCat => {
            if cfg!(not(feature = "ethercat")) {
                return Err(
                    "this plc-runtime is built without EtherCAT. Build it with --features \
                     ethercat, or use --fieldbus sim"
                        .to_string(),
                );
            }
            let interface = options.interface.as_ref().unwrap_or(&config.plc.interface);
            let line = rack.ethercat(EtherCatSettings {
                interface: interface.trim().to_string(),
                dc_sync0: config.plc.dc_sync0,
                period: scan.period,
                tx_rx_cpu_core: options.tx_rx_cpu_core,
                max_wkc_errors: options.max_bus_errors,
            })?;
            let lock = Exclusive::bus("EtherCAT interface", &line.interface)?;
            let bus = EtherCatAdapter::new(
                line,
                terminals(config),
                scan.rt.clone(),
                scan.watchdog_timeout,
            )?;
            OpenBus {
                kind,
                sim: None,
                status: Some(bus.status()),
                lock: Some(lock),
                bus: Box::new(bus),
            }
        }
        BusKind::Modbus => {
            let device = rack.modbus(options.modbus_addr.clone(), options.max_bus_errors)?;
            // An IPv4 address can also be written as an IPv6 one.
            let (ip, port) = (device.remote_addr.ip(), device.remote_addr.port());
            let address = SocketAddr::new(ip.to_canonical(), port).to_string();
            let lock = Exclusive::bus("Modbus device", &address)?;
            let bus = ModbusTcpFieldbus::new(device, scan.watchdog_timeout)
                .map_err(|e| format!("cannot start the Modbus thread: {e}"))?;
            OpenBus {
                kind,
                sim: None,
                status: Some(bus.status()),
                lock: Some(lock),
                bus: Box::new(bus),
            }
        }
    })
}

/// Every device on the line. `Rack` has checked that slot 0 is the CPU.
fn terminals(config: &MachineConfig) -> Vec<Terminal> {
    let devices = config.slots.iter().filter(|slot| slot.slot > 0);
    devices
        .map(|slot| Terminal {
            slot: slot.slot,
            name: slot.module.trim().to_string(),
            vendor_id: slot.vendor_id,
            product_code: slot.product_code,
            revision: slot.revision,
        })
        .collect()
}
