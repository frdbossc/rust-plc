//! Chooses and makes the fieldbus.

use std::time::Duration;

use clap::ValueEnum;
use plc_core::Fieldbus;
use plc_fieldbus::{EtherCatAdapter, ModbusTcpFieldbus};
use plc_project::MachineConfig;
use plc_sim::{SimInputs, SimulatedFieldbus};
use plc_vm::{AI_CHANNELS, AQ_CHANNELS, DI_BYTES, DQ_BYTES};

use crate::rack::{EtherCatSettings, Rack};
use crate::AXES;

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
}

/// Checks the rack, also when the simulator is used, so mistakes in it show up early.
pub fn open(
    config: &MachineConfig,
    options: &BusOptions,
    period: Duration,
) -> Result<OpenBus, String> {
    let rack = Rack::new(&config.slots)?;
    let kind = options
        .kind
        .map_or_else(|| BusKind::of_project(config), Ok)?;
    let mut sim = None;
    let bus: Bus = match kind {
        BusKind::Sim => {
            let bus = SimulatedFieldbus::new(period);
            sim = Some(bus.inputs());
            Box::new(bus)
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
            Box::new(EtherCatAdapter::new(rack.ethercat(EtherCatSettings {
                interface: interface.trim().to_string(),
                dc_sync0: config.plc.dc_sync0,
                period,
                tx_rx_cpu_core: options.tx_rx_cpu_core,
                max_wkc_errors: options.max_bus_errors,
            })?))
        }
        BusKind::Modbus => {
            let config = rack.modbus(options.modbus_addr.clone(), options.max_bus_errors)?;
            Box::new(ModbusTcpFieldbus::new(config))
        }
    };
    Ok(OpenBus { bus, kind, sim })
}
