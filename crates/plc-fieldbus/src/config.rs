//! Typed EtherCAT network configuration and validation.

use plc_core::PlcError;

#[derive(Clone, Debug)]
pub struct IoSlaveMapping {
    /// Expected EtherCAT slave ring position (0-based).
    pub position: u16,
    /// Optional expected vendor/product IDs for bus topology verification.
    pub vendor_id: Option<u32>,
    pub product_code: Option<u32>,
    /// Offset in bytes inside the PLC process image (`DI` / `DQ`).
    pub di_offset: usize,
    pub di_len: usize,
    pub dq_offset: usize,
    pub dq_len: usize,
}

#[derive(Clone, Debug)]
pub struct DriveSlaveMapping {
    /// Expected EtherCAT slave ring position (0-based).
    pub position: u16,
    /// Axis index inside `ProcessImage::axes_in` / `axes_out`.
    pub axis_index: usize,
    /// Enable Distributed Clocks (DC) SYNC0 on this drive.
    pub use_dc_sync0: bool,
    /// SYNC0 cycle time in nanoseconds (typically matches PLC scan period).
    pub sync0_period_ns: u64,
    /// Write standard CiA 402 `0x1C12` / `0x1C13` CSP PDO assignments via CoE SDO during PRE-OP.
    pub configure_standard_pdos: bool,
    /// Optional expected vendor/product IDs for startup verification.
    pub vendor_id: Option<u32>,
    pub product_code: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct EtherCatConfig {
    /// Dedicated Linux network interface name (e.g., `"enp2s0"` on Intel I210/I226).
    pub interface: String,
    /// Optional CPU core index to pin the `io_uring` raw-socket TX/RX worker thread.
    pub tx_rx_cpu_core: Option<usize>,
    /// Expected cycle period in nanoseconds (used for DC SYNC0 setup).
    pub cycle_period_ns: u64,
    /// Maximum allowed consecutive working-counter (WKC) mismatches before fault.
    pub max_wkc_errors: u32,
    pub io_slaves: Vec<IoSlaveMapping>,
    pub drives: Vec<DriveSlaveMapping>,
}

impl EtherCatConfig {
    /// Returns `true` if any drive requests Distributed Clocks SYNC0.
    pub fn uses_dc_sync0(&self) -> bool {
        self.drives.iter().any(|d| d.use_dc_sync0)
    }

    /// Validates offsets and axis indices against the compiled `ProcessImage` bounds.
    pub fn validate<const DI: usize, const DO: usize, const AXES: usize>(
        &self,
    ) -> Result<(), PlcError> {
        if self.interface.trim().is_empty() || self.cycle_period_ns == 0 {
            return Err(PlcError::InvalidConfig);
        }

        for io in &self.io_slaves {
            if io.di_offset.saturating_add(io.di_len) > DI {
                return Err(PlcError::InvalidConfig);
            }
            if io.dq_offset.saturating_add(io.dq_len) > DO {
                return Err(PlcError::InvalidConfig);
            }
        }

        for drv in &self.drives {
            if drv.axis_index >= AXES {
                return Err(PlcError::InvalidConfig);
            }
            if drv.use_dc_sync0 && drv.sync0_period_ns == 0 {
                return Err(PlcError::InvalidConfig);
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_io_and_axis_bounds() {
        let cfg = EtherCatConfig {
            interface: "enp2s0".into(),
            tx_rx_cpu_core: None,
            cycle_period_ns: 1_000_000,
            max_wkc_errors: 3,
            io_slaves: vec![IoSlaveMapping {
                position: 0,
                vendor_id: Some(0x0000_0002),
                product_code: Some(0x044C_2C52),
                di_offset: 0,
                di_len: 2,
                dq_offset: 0,
                dq_len: 2,
            }],
            drives: vec![DriveSlaveMapping {
                position: 1,
                axis_index: 0,
                use_dc_sync0: true,
                sync0_period_ns: 1_000_000,
                configure_standard_pdos: false,
                vendor_id: None,
                product_code: None,
            }],
        };
        assert!(cfg.validate::<8, 8, 2>().is_ok());
        assert!(cfg.uses_dc_sync0());
        assert_eq!(cfg.validate::<1, 8, 2>(), Err(PlcError::InvalidConfig));
        assert_eq!(cfg.validate::<8, 8, 0>(), Err(PlcError::InvalidConfig));
    }
}
