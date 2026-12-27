//! Symbolic tag dictionary and declarative EtherCAT hardware topology.
//!
//! Replaces proprietary binary PLC project databases with human- and
//! agent-readable open metadata exposed over REST (`/api/tags`) and MCP.

use plc_fieldbus::{
    AnalogChannelFormat, AnalogSlaveMapping, DriveSlaveMapping, EtherCatConfig, IoSlaveMapping,
};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TagDirection {
    Input,
    Output,
    Internal,
    Retentive,
}

impl TagDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Output => "output",
            Self::Internal => "internal",
            Self::Retentive => "retentive",
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub struct TagDef {
    pub name: &'static str,
    pub address: &'static str,
    pub data_type: &'static str,
    pub direction: TagDirection,
    pub unit: &'static str,
    pub safety_critical: bool,
    pub description: &'static str,
}

/// Complete symbolic tag table for the 2-axis packaging & sealing cell.
pub const CELL_TAGS: &[TagDef] = &[
    TagDef {
        name: "Safety.EStopHealthy",
        address: "%IX0.0",
        data_type: "BOOL",
        direction: TagDirection::Input,
        unit: "",
        safety_critical: true,
        description: "Hardwired E-stop circuit feedback (1 = healthy, 0 = tripped)",
    },
    TagDef {
        name: "Operator.StartBtn",
        address: "%IX0.1",
        data_type: "BOOL",
        direction: TagDirection::Input,
        unit: "",
        safety_critical: false,
        description: "Momentary cycle start pushbutton",
    },
    TagDef {
        name: "Operator.StopBtn",
        address: "%IX0.2",
        data_type: "BOOL",
        direction: TagDirection::Input,
        unit: "",
        safety_critical: false,
        description: "Momentary cycle pause/stop pushbutton",
    },
    TagDef {
        name: "Operator.ResetBtn",
        address: "%IX0.3",
        data_type: "BOOL",
        direction: TagDirection::Input,
        unit: "",
        safety_critical: false,
        description: "Fault acknowledge and CiA 402 drive reset pushbutton",
    },
    TagDef {
        name: "Conveyor.HomeSensor",
        address: "%IX0.4",
        data_type: "BOOL",
        direction: TagDirection::Input,
        unit: "",
        safety_critical: false,
        description: "Axis 0 home proximity switch (|pos| < 500 counts)",
    },
    TagDef {
        name: "Press.UpperLimitSensor",
        address: "%IX0.5",
        data_type: "BOOL",
        direction: TagDirection::Input,
        unit: "",
        safety_critical: true,
        description: "Axis 1 retracted upper limit switch (pos <= 200 counts)",
    },
    TagDef {
        name: "Conveyor.PartPresentEye",
        address: "%IX0.6",
        data_type: "BOOL",
        direction: TagDirection::Input,
        unit: "",
        safety_critical: false,
        description: "Infeed photoeye detecting product in sealing pocket",
    },
    TagDef {
        name: "StackLight.RunGreen",
        address: "%QX0.0",
        data_type: "BOOL",
        direction: TagDirection::Output,
        unit: "",
        safety_critical: false,
        description: "Green stack-light beacon (AUTO_RUNNING)",
    },
    TagDef {
        name: "StackLight.FaultRed",
        address: "%QX0.1",
        data_type: "BOOL",
        direction: TagDirection::Output,
        unit: "",
        safety_critical: false,
        description: "Red stack-light fault beacon",
    },
    TagDef {
        name: "Press.ClampSolenoid",
        address: "%QX0.2",
        data_type: "BOOL",
        direction: TagDirection::Output,
        unit: "",
        safety_critical: true,
        description: "Pneumatic product clamp valve energized during press dwell",
    },
    TagDef {
        name: "Heater.TemperaturePV",
        address: "%IW0",
        data_type: "REAL",
        direction: TagDirection::Input,
        unit: "degC",
        safety_critical: true,
        description: "Sealing bar RTD temperature scaled 0..27648 -> 0..200 C",
    },
    TagDef {
        name: "Heater.PowerCV",
        address: "%QW0",
        data_type: "REAL",
        direction: TagDirection::Output,
        unit: "%",
        safety_critical: true,
        description: "Sealing bar SSR proportional output 0..100% (forced 0% on E-stop/fault)",
    },
    TagDef {
        name: "Axis0.Conveyor",
        address: "EtherCAT.Slave3",
        data_type: "CIA402_AXIS",
        direction: TagDirection::Internal,
        unit: "counts",
        safety_critical: true,
        description: "Indexing conveyor servo (40,000 counts per product pitch, CSP mode)",
    },
    TagDef {
        name: "Axis1.SealingPress",
        address: "EtherCAT.Slave4",
        data_type: "CIA402_AXIS",
        direction: TagDirection::Internal,
        unit: "counts",
        safety_critical: true,
        description: "Vertical sealing press servo (0 = home, 20,000 = seal contact, CSP mode)",
    },
    TagDef {
        name: "Retain.TotalPartsProduced",
        address: "%MR0",
        data_type: "ULINT",
        direction: TagDirection::Retentive,
        unit: "parts",
        safety_critical: false,
        description: "CRC32-protected retentive lifetime good part counter",
    },
    TagDef {
        name: "Retain.HeaterSetpointC",
        address: "%MR16",
        data_type: "LREAL",
        direction: TagDirection::Retentive,
        unit: "degC",
        safety_critical: false,
        description: "CRC32-protected retentive sealing bar temperature setpoint (0..180 C)",
    },
];

/// Reference physical EtherCAT network topology for this machine cell
/// (EK1100 coupler + EL1008 8xDI + EL2008 8xDO + 2x CiA 402 servo drives).
pub fn reference_ethercat_config(period_ns: u64) -> EtherCatConfig {
    EtherCatConfig {
        interface: "enp2s0".to_string(),
        tx_rx_cpu_core: Some(1),
        cycle_period_ns: period_ns,
        max_wkc_errors: 3,
        io_slaves: vec![
            IoSlaveMapping {
                position: 1, // EL1008 8-ch 24V DI (after EK1100 coupler at pos 0)
                vendor_id: Some(0x0000_0002),
                product_code: Some(0x03F0_3052),
                di_offset: 0,
                di_len: 1,
                dq_offset: 0,
                dq_len: 0,
            },
            IoSlaveMapping {
                position: 2, // EL2008 8-ch 24V DO
                vendor_id: Some(0x0000_0002),
                product_code: Some(0x07D8_3052),
                di_offset: 0,
                di_len: 0,
                dq_offset: 0,
                dq_len: 1,
            },
        ],
        analog_slaves: vec![AnalogSlaveMapping {
            position: 3, // EL3004 / EL4004 Analog Process I/O
            ai_offset: 0,
            ai_channels: 4,
            ai_format: AnalogChannelFormat::StatusAndI16,
            aq_offset: 0,
            aq_channels: 4,
            aq_format: AnalogChannelFormat::CompactI16,
        }],
        encoder_slaves: vec![],
        drives: vec![
            DriveSlaveMapping {
                position: 3,
                axis_index: 0,
                use_dc_sync0: true,
                sync0_period_ns: period_ns,
                configure_standard_pdos: true,
                vendor_id: None,
                product_code: None,
            },
            DriveSlaveMapping {
                position: 4,
                axis_index: 1,
                use_dc_sync0: true,
                sync0_period_ns: period_ns,
                configure_standard_pdos: true,
                vendor_id: None,
                product_code: None,
            },
        ],
    }
}
