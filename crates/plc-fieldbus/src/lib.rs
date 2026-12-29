//! Hardware fieldbus configuration, Distributed Clocks PI drift controller,
//! CiA 402 PDO codecs, `ethercrab` Linux `io_uring` EtherCAT MainDevice driver,
//! and Modbus TCP driver.

pub mod config;
pub mod dc_sync;
pub mod ethercat;
pub mod line_check;
pub mod modbus;
pub mod pdo;
pub mod scan;
pub mod status;

pub use config::{
    AnalogChannelFormat, AnalogSlaveMapping, DriveSlaveMapping, EncoderFormat, EncoderSlaveMapping,
    EtherCatConfig, IoSlaveMapping,
};
pub use dc_sync::DcClockPi;
pub use ethercat::EtherCatAdapter;
pub use line_check::Terminal;
pub use modbus::{ModbusError, ModbusTcpClient, ModbusTcpConfig, ModbusTcpFieldbus};
pub use pdo::{pack_cia402_rx_pdo, unpack_cia402_tx_pdo, CIA402_RX_PDO_LEN, CIA402_TX_PDO_LEN};
pub use scan::{render_hardware_toml, ScannedDevice};
pub use status::{outputs_are_off, BusStatus};
