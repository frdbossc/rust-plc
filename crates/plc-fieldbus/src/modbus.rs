//! Modbus TCP: the client for one connection, and [`ModbusTcpFieldbus`] in `fieldbus.rs`, which
//! keeps a device up to date without holding up the scan.

mod fieldbus;

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

pub use fieldbus::ModbusTcpFieldbus;

/// Standard Modbus Application Protocol (MBAP) protocol identifier.
const MODBUS_PROTOCOL_ID: u16 = 0x0000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModbusError {
    Io(String),
    InvalidHeader,
    TransactionMismatch { expected: u16, got: u16 },
    Exception { function: u8, code: u8 },
    InvalidPayload,
}

impl From<io::Error> for ModbusError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

impl fmt::Display for ModbusError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(text) => f.write_str(text),
            Self::Exception { function, code } => {
                write!(f, "it refuses function {function} with exception {code}")
            }
            Self::InvalidHeader | Self::TransactionMismatch { .. } | Self::InvalidPayload => {
                f.write_str("its answer is not valid Modbus")
            }
        }
    }
}

impl ModbusError {
    /// After anything but a proper answer, the next bytes on the connection may belong to an old
    /// request. Then only a new connection helps.
    pub fn breaks_connection(&self) -> bool {
        !matches!(self, Self::Exception { .. })
    }
}

/// Synchronous, zero-dependency Modbus TCP client (`FC 01, 02, 03, 04, 05, 06, 0F, 10`).
pub struct ModbusTcpClient {
    stream: TcpStream,
    /// For one request and its whole answer.
    timeout: Duration,
    unit_id: u8,
    next_tx_id: u16,
}

impl ModbusTcpClient {
    pub fn connect(addr: SocketAddr, unit_id: u8, timeout: Duration) -> Result<Self, ModbusError> {
        let stream = TcpStream::connect_timeout(&addr, timeout)?;
        stream.set_nodelay(true)?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(Self {
            stream,
            timeout,
            unit_id,
            next_tx_id: 1,
        })
    }

    /// FC `0x01` — Read Coils (`0x` discrete outputs).
    pub fn read_coils(&mut self, start_addr: u16, count: u16) -> Result<Vec<bool>, ModbusError> {
        self.read_bits(0x01, start_addr, count)
    }

    /// FC `0x02` — Read Discrete Inputs (`1x` inputs).
    pub fn read_discrete_inputs(
        &mut self,
        start_addr: u16,
        count: u16,
    ) -> Result<Vec<bool>, ModbusError> {
        self.read_bits(0x02, start_addr, count)
    }

    /// FC `0x03` — Read Holding Registers (`4x` registers).
    pub fn read_holding_registers(
        &mut self,
        start_addr: u16,
        count: u16,
    ) -> Result<Vec<u16>, ModbusError> {
        self.read_words(0x03, start_addr, count)
    }

    /// FC `0x04` — Read Input Registers (`3x` analog inputs).
    pub fn read_input_registers(
        &mut self,
        start_addr: u16,
        count: u16,
    ) -> Result<Vec<u16>, ModbusError> {
        self.read_words(0x04, start_addr, count)
    }

    /// FC `0x05` — Write Single Coil.
    pub fn write_single_coil(&mut self, addr: u16, value: bool) -> Result<(), ModbusError> {
        let raw_val: u16 = if value { 0xFF00 } else { 0x0000 };
        let mut pdu = [0u8; 5];
        pdu[0] = 0x05;
        pdu[1..3].copy_from_slice(&addr.to_be_bytes());
        pdu[3..5].copy_from_slice(&raw_val.to_be_bytes());
        let resp = self.transact(&pdu)?;
        if resp != pdu {
            return Err(ModbusError::InvalidPayload);
        }
        Ok(())
    }

    /// FC `0x06` — Write Single Holding Register.
    pub fn write_single_register(&mut self, addr: u16, value: u16) -> Result<(), ModbusError> {
        let mut pdu = [0u8; 5];
        pdu[0] = 0x06;
        pdu[1..3].copy_from_slice(&addr.to_be_bytes());
        pdu[3..5].copy_from_slice(&value.to_be_bytes());
        let resp = self.transact(&pdu)?;
        if resp != pdu {
            return Err(ModbusError::InvalidPayload);
        }
        Ok(())
    }

    /// FC `0x0F` — Write Multiple Coils (packed LSB-first per byte).
    pub fn write_multiple_coils(
        &mut self,
        start_addr: u16,
        coils: &[bool],
    ) -> Result<(), ModbusError> {
        if coils.is_empty() || coils.len() > 1968 {
            return Err(ModbusError::InvalidPayload);
        }
        let count = coils.len() as u16;
        let byte_count = coils.len().div_ceil(8);
        let mut pdu = Vec::with_capacity(6 + byte_count);
        pdu.push(0x0F);
        pdu.extend_from_slice(&start_addr.to_be_bytes());
        pdu.extend_from_slice(&count.to_be_bytes());
        pdu.push(byte_count as u8);
        let mut packed = vec![0u8; byte_count];
        for (i, &bit) in coils.iter().enumerate() {
            if bit {
                packed[i / 8] |= 1u8 << (i % 8);
            }
        }
        pdu.extend_from_slice(&packed);

        let resp = self.transact(&pdu)?;
        if resp != pdu[..5] {
            return Err(ModbusError::InvalidPayload);
        }
        Ok(())
    }

    /// FC `0x10` — Write Multiple Holding Registers.
    pub fn write_multiple_registers(
        &mut self,
        start_addr: u16,
        values: &[u16],
    ) -> Result<(), ModbusError> {
        if values.is_empty() || values.len() > 123 {
            return Err(ModbusError::InvalidPayload);
        }
        let count = values.len() as u16;
        let byte_count = (values.len() * 2) as u8;
        let mut pdu = Vec::with_capacity(6 + values.len() * 2);
        pdu.push(0x10);
        pdu.extend_from_slice(&start_addr.to_be_bytes());
        pdu.extend_from_slice(&count.to_be_bytes());
        pdu.push(byte_count);
        for &v in values {
            pdu.extend_from_slice(&v.to_be_bytes());
        }

        let resp = self.transact(&pdu)?;
        if resp != pdu[..5] {
            return Err(ModbusError::InvalidPayload);
        }
        Ok(())
    }

    fn read_bits(&mut self, fc: u8, start_addr: u16, count: u16) -> Result<Vec<bool>, ModbusError> {
        if count == 0 || count > 2000 {
            return Err(ModbusError::InvalidPayload);
        }
        let mut pdu = [0u8; 5];
        pdu[0] = fc;
        pdu[1..3].copy_from_slice(&start_addr.to_be_bytes());
        pdu[3..5].copy_from_slice(&count.to_be_bytes());

        let resp = self.transact(&pdu)?;
        let expected_bytes = (count as usize).div_ceil(8);
        if resp.len() != 2 + expected_bytes || resp[0] != fc || resp[1] as usize != expected_bytes {
            return Err(ModbusError::InvalidPayload);
        }
        let mut bits = Vec::with_capacity(count as usize);
        for i in 0..(count as usize) {
            bits.push((resp[2 + i / 8] & (1u8 << (i % 8))) != 0);
        }
        Ok(bits)
    }

    fn read_words(&mut self, fc: u8, start_addr: u16, count: u16) -> Result<Vec<u16>, ModbusError> {
        if count == 0 || count > 125 {
            return Err(ModbusError::InvalidPayload);
        }
        let mut pdu = [0u8; 5];
        pdu[0] = fc;
        pdu[1..3].copy_from_slice(&start_addr.to_be_bytes());
        pdu[3..5].copy_from_slice(&count.to_be_bytes());

        let resp = self.transact(&pdu)?;
        let expected_bytes = (count as usize) * 2;
        if resp.len() != 2 + expected_bytes || resp[0] != fc || resp[1] as usize != expected_bytes {
            return Err(ModbusError::InvalidPayload);
        }
        let mut words = Vec::with_capacity(count as usize);
        for &pair in resp[2..].as_chunks::<2>().0 {
            words.push(u16::from_be_bytes(pair));
        }
        Ok(words)
    }

    /// Fills `buf`, also when the bytes come one by one.
    fn read_until(&mut self, deadline: Instant, buf: &mut [u8]) -> io::Result<()> {
        let mut filled = 0;
        while filled < buf.len() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            self.stream.set_read_timeout(Some(left))?;
            match self.stream.read(&mut buf[filled..]) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn transact(&mut self, pdu: &[u8]) -> Result<Vec<u8>, ModbusError> {
        let tx_id = self.next_tx_id;
        self.next_tx_id = self.next_tx_id.wrapping_add(1).max(1);

        let mbap_len = (1 + pdu.len()) as u16;
        let mut frame = Vec::with_capacity(7 + pdu.len());
        frame.extend_from_slice(&tx_id.to_be_bytes());
        frame.extend_from_slice(&MODBUS_PROTOCOL_ID.to_be_bytes());
        frame.extend_from_slice(&mbap_len.to_be_bytes());
        frame.push(self.unit_id);
        frame.extend_from_slice(pdu);

        let deadline = Instant::now() + self.timeout;
        self.stream.write_all(&frame)?;

        let mut hdr = [0u8; 7];
        self.read_until(deadline, &mut hdr)?;
        let rx_tx_id = u16::from_be_bytes([hdr[0], hdr[1]]);
        let rx_proto = u16::from_be_bytes([hdr[2], hdr[3]]);
        let rx_len = u16::from_be_bytes([hdr[4], hdr[5]]) as usize;

        if rx_proto != MODBUS_PROTOCOL_ID || !(2..=260).contains(&rx_len) {
            return Err(ModbusError::InvalidHeader);
        }
        if rx_tx_id != tx_id {
            return Err(ModbusError::TransactionMismatch {
                expected: tx_id,
                got: rx_tx_id,
            });
        }

        let mut rx_pdu = vec![0u8; rx_len - 1];
        self.read_until(deadline, &mut rx_pdu)?;

        if (rx_pdu[0] & 0x80) != 0 {
            let err_code = rx_pdu.get(1).copied().unwrap_or(0xFF);
            return Err(ModbusError::Exception {
                function: rx_pdu[0] & 0x7F,
                code: err_code,
            });
        }

        Ok(rx_pdu)
    }
}

#[derive(Clone, Debug)]
pub struct ModbusTcpConfig {
    pub remote_addr: SocketAddr,
    pub unit_id: u8,
    /// For the connect, and for each request with its answer.
    pub socket_timeout: Duration,
    pub poll_interval: Duration,
    /// Starting address & bit count for `FC 0x02` Discrete Inputs -> `ProcessImage::di`.
    pub di_start_addr: u16,
    pub di_bit_count: u16,
    /// Starting address & bit count for `FC 0x0F` Coils <- `ProcessImage::dq`.
    pub dq_start_addr: u16,
    pub dq_bit_count: u16,
    /// Starting address & word count for `FC 0x04` Input Registers -> `ProcessImage::ai`.
    pub ai_start_addr: u16,
    pub ai_reg_count: u16,
    /// Starting address & word count for `FC 0x10` Holding Registers <- `ProcessImage::aq`.
    pub aq_start_addr: u16,
    pub aq_reg_count: u16,
    /// This many failed exchanges in a row are a lost connection.
    pub max_comm_errors: u32,
}
