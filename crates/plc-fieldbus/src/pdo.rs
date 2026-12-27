//! Zero-allocation little-endian PDO packers/unpackers for standard CiA 402
//! EtherCAT drives (compatible with Beckhoff AX5xxx, Delta ASDA-E3, Leadshine
//! EL7, Kinco FD, Inovance IS620N, etc. when mapped to standard CSP/CSV/CST PDOs).

use plc_core::{AxisCommand, AxisFeedback};

/// Standard compact RxPDO (Master -> Drive) layout (13 bytes):
/// - `[0..2]`   `0x6040:00` Controlword (`u16`)
/// - `[2]`      `0x6060:00` Modes of operation (`i8`)
/// - `[3..7]`   `0x607A:00` Target position (`i32`)
/// - `[7..11]`  `0x60FF:00` Target velocity (`i32`)
/// - `[11..13]` `0x6071:00` Target torque (`i16`)
pub const CIA402_RX_PDO_LEN: usize = 13;

/// Standard compact TxPDO (Drive -> Master) layout (15 bytes):
/// - `[0..2]`   `0x6041:00` Statusword (`u16`)
/// - `[2]`      `0x6061:00` Modes of operation display (`i8`)
/// - `[3..7]`   `0x6064:00` Position actual value (`i32`)
/// - `[7..11]`  `0x606C:00` Velocity actual value (`i32`)
/// - `[11..13]` `0x6077:00` Torque actual value (`i16`)
/// - `[13..15]` `0x603F:00` Error code (`u16`)
pub const CIA402_TX_PDO_LEN: usize = 15;

#[inline]
pub fn pack_cia402_rx_pdo(cmd: &AxisCommand, out: &mut [u8; CIA402_RX_PDO_LEN]) {
    out[0..2].copy_from_slice(&cmd.control_word.to_le_bytes());
    out[2] = cmd.mode_of_op as u8;
    out[3..7].copy_from_slice(&cmd.target_position.to_le_bytes());
    out[7..11].copy_from_slice(&cmd.target_velocity.to_le_bytes());
    out[11..13].copy_from_slice(&cmd.target_torque.to_le_bytes());
}

#[inline]
pub fn unpack_cia402_tx_pdo(raw: &[u8; CIA402_TX_PDO_LEN]) -> AxisFeedback {
    AxisFeedback {
        status_word: u16::from_le_bytes([raw[0], raw[1]]),
        mode_display: raw[2] as i8,
        actual_position: i32::from_le_bytes([raw[3], raw[4], raw[5], raw[6]]),
        actual_velocity: i32::from_le_bytes([raw[7], raw[8], raw[9], raw[10]]),
        actual_torque: i16::from_le_bytes([raw[11], raw[12]]),
        error_code: u16::from_le_bytes([raw[13], raw[14]]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rx_pdo_little_endian_layout() {
        let cmd = AxisCommand {
            control_word: 0x000F,
            mode_of_op: 8,
            target_position: -123_456,
            target_velocity: 50_000,
            target_torque: -250,
        };
        let mut buf = [0u8; CIA402_RX_PDO_LEN];
        pack_cia402_rx_pdo(&cmd, &mut buf);
        assert_eq!(u16::from_le_bytes([buf[0], buf[1]]), 0x000F);
        assert_eq!(buf[2] as i8, 8);
        assert_eq!(
            i32::from_le_bytes([buf[3], buf[4], buf[5], buf[6]]),
            -123_456
        );
        assert_eq!(
            i32::from_le_bytes([buf[7], buf[8], buf[9], buf[10]]),
            50_000
        );
        assert_eq!(i16::from_le_bytes([buf[11], buf[12]]), -250);
    }

    #[test]
    fn tx_pdo_round_trip_bytes() {
        let mut raw = [0u8; CIA402_TX_PDO_LEN];
        raw[0..2].copy_from_slice(&0x0227u16.to_le_bytes());
        raw[2] = 8;
        raw[3..7].copy_from_slice(&99_000i32.to_le_bytes());
        raw[7..11].copy_from_slice(&(-1_500i32).to_le_bytes());
        raw[11..13].copy_from_slice(&120i16.to_le_bytes());
        raw[13..15].copy_from_slice(&0x2310u16.to_le_bytes());

        let fb = unpack_cia402_tx_pdo(&raw);
        assert_eq!(fb.status_word, 0x0227);
        assert_eq!(fb.mode_display, 8);
        assert_eq!(fb.actual_position, 99_000);
        assert_eq!(fb.actual_velocity, -1_500);
        assert_eq!(fb.actual_torque, 120);
        assert_eq!(fb.error_code, 0x2310);
    }
}
