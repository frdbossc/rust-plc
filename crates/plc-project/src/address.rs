//! The points of the process image, by the byte addresses of R-10.4.2. Forces, simulated
//! inputs, scenario files and tags use these and nothing else.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// A point of the process image. Serialized as text, such as `"%IX0.0"`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Address {
    /// `%IXb.n`, byte and bit 0 to 7.
    Di { byte: u8, bit: u8 },
    /// `%QXb.n`, byte and bit 0 to 7.
    Dq { byte: u8, bit: u8 },
    /// Analog input 0 to 7, `%IW64` and every second byte up to `%IW78`.
    Ai(u8),
    /// Analog output 0 to 7, `%QW64` to `%QW78`.
    Aq(u8),
    /// Encoder 0 to 3, `%ID80`, `%ID84`, `%ID88` and `%ID92`.
    Enc(u8),
}

const ANALOG_START: u8 = 64;
const ENCODER_START: u8 = 80;

impl Address {
    /// All points, in the order of the enum.
    pub fn all() -> impl Iterator<Item = Address> {
        let bits = || (0..8).flat_map(|byte| (0..8).map(move |bit| (byte, bit)));
        let di = bits().map(|(byte, bit)| Address::Di { byte, bit });
        let dq = bits().map(|(byte, bit)| Address::Dq { byte, bit });
        di.chain(dq)
            .chain((0..8).map(Address::Ai))
            .chain((0..8).map(Address::Aq))
            .chain((0..4).map(Address::Enc))
    }

    /// `%I`, otherwise `%Q`.
    pub fn is_input(self) -> bool {
        matches!(self, Address::Di { .. } | Address::Ai(_) | Address::Enc(_))
    }

    /// The first byte, as in the address.
    pub fn byte(self) -> u8 {
        match self {
            Address::Di { byte, .. } | Address::Dq { byte, .. } => byte,
            Address::Ai(channel) | Address::Aq(channel) => ANALOG_START + 2 * channel,
            Address::Enc(channel) => ENCODER_START + 4 * channel,
        }
    }

    /// Only for a digital point.
    pub fn bit(self) -> Option<u8> {
        match self {
            Address::Di { bit, .. } | Address::Dq { bit, .. } => Some(bit),
            _ => None,
        }
    }

    /// Bytes: 1, 2 or 4. A digital point is a bit in 1 byte.
    pub fn size(self) -> u8 {
        match self {
            Address::Di { .. } | Address::Dq { .. } => 1,
            Address::Ai(_) | Address::Aq(_) => 2,
            Address::Enc(_) => 4,
        }
    }
}

/// Why a text is not a point.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddressError {
    pub text: String,
    pub reason: String,
}

impl fmt::Display for AddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid address {:?}: {}", self.text, self.reason)
    }
}

impl std::error::Error for AddressError {}

const FORM: &str = "expected %IX0.0 to %IX7.7, %QX0.0 to %QX7.7, %IW64 to %IW78, %QW64 to %QW78 \
                    or %ID80 to %ID92";
const BITS: &str = "byte and bit must be 0 to 7";
const ANALOG: &str = "analog channels are at the even bytes 64 to 78";
const ENCODERS: &str = "encoders are at 80, 84, 88 and 92";

/// A decimal number without sign, spaces or leading zeros. `None` for another form. A number
/// that is too large becomes the largest one.
fn number(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let is_plain = digits && (text.len() == 1 || !text.starts_with('0'));
    is_plain.then(|| text.parse().unwrap_or(u32::MAX))
}

/// The number of the channel at `byte`.
fn channel(text: &str, start: u8, size: u32, count: u32, wrong: &str) -> Result<u8, String> {
    let byte = number(text).ok_or(FORM)?;
    let offset = byte.checked_sub(start.into()).ok_or(wrong)?;
    if offset % size != 0 || offset / size >= count {
        return Err(wrong.to_string());
    }
    Ok((offset / size) as u8)
}

fn parse(text: &str) -> Result<Address, String> {
    let upper = text.strip_prefix('%').unwrap_or(text).to_ascii_uppercase();
    // Projects from before had channels instead of bytes.
    if let Some(encoder) = upper.strip_prefix("ENC").and_then(number) {
        return Err(match u8::try_from(encoder) {
            Ok(encoder @ 0..=3) => {
                let new = Address::Enc(encoder);
                format!("encoder {encoder} is {new} now")
            }
            _ => ENCODERS.to_string(),
        });
    }
    let (is_input, rest) = match (upper.strip_prefix('I'), upper.strip_prefix('Q')) {
        (Some(rest), _) => (true, rest),
        (_, Some(rest)) => (false, rest),
        _ => return Err(FORM.to_string()),
    };
    if let Some(rest) = rest.strip_prefix('W') {
        let analog = |rest| channel(rest, ANALOG_START, 2, 8, ANALOG);
        return match (is_input, number(rest)) {
            (true, Some(old @ 0..=7)) => Err(format!(
                "{ANALOG}: channel {old} is {} now",
                Address::Ai(old as u8)
            )),
            (false, Some(old @ 0..=7)) => Err(format!(
                "{ANALOG}: channel {old} is {} now",
                Address::Aq(old as u8)
            )),
            (true, _) => analog(rest).map(Address::Ai),
            (false, _) => analog(rest).map(Address::Aq),
        };
    }
    if let Some(rest) = rest.strip_prefix('D').filter(|_| is_input) {
        return channel(rest, ENCODER_START, 4, 4, ENCODERS).map(Address::Enc);
    }
    // `%I0.3` is the same as `%IX0.3` (R-10.1.1).
    let (byte, bit) = rest
        .strip_prefix('X')
        .unwrap_or(rest)
        .split_once('.')
        .ok_or(FORM)?;
    let (byte, bit) = (number(byte).ok_or(FORM)?, number(bit).ok_or(FORM)?);
    if byte > 7 || bit > 7 {
        return Err(BITS.to_string());
    }
    let (byte, bit) = (byte as u8, bit as u8);
    Ok(if is_input {
        Address::Di { byte, bit }
    } else {
        Address::Dq { byte, bit }
    })
}

impl FromStr for Address {
    type Err = AddressError;

    /// Ignores case. The `%` is optional.
    fn from_str(text: &str) -> Result<Address, AddressError> {
        parse(text).map_err(|reason| AddressError {
            text: text.to_string(),
            reason,
        })
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let area = if self.is_input() { 'I' } else { 'Q' };
        let byte = self.byte();
        match self.bit() {
            Some(bit) => write!(f, "%{area}X{byte}.{bit}"),
            None if self.size() == 2 => write!(f, "%{area}W{byte}"),
            None => write!(f, "%{area}D{byte}"),
        }
    }
}

impl TryFrom<String> for Address {
    type Error = AddressError;

    fn try_from(text: String) -> Result<Address, AddressError> {
        text.parse()
    }
}

impl From<Address> for String {
    fn from(address: Address) -> String {
        address.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_point_has_its_own_text() {
        let all: Vec<_> = Address::all().collect();
        assert_eq!(all.len(), 64 + 64 + 8 + 8 + 4);
        let texts: std::collections::HashSet<_> = all.iter().map(Address::to_string).collect();
        assert_eq!(texts.len(), all.len());
        for address in all {
            assert_eq!(address.to_string().parse(), Ok(address));
        }
    }

    #[test]
    fn points_and_their_places() {
        for (text, address, canonical, byte, size) in [
            ("%IX0.0", Address::Di { byte: 0, bit: 0 }, "%IX0.0", 0, 1),
            ("ix7.7", Address::Di { byte: 7, bit: 7 }, "%IX7.7", 7, 1),
            ("%i0.3", Address::Di { byte: 0, bit: 3 }, "%IX0.3", 0, 1),
            ("%qX3.4", Address::Dq { byte: 3, bit: 4 }, "%QX3.4", 3, 1),
            ("Q3.4", Address::Dq { byte: 3, bit: 4 }, "%QX3.4", 3, 1),
            ("iw64", Address::Ai(0), "%IW64", 64, 2),
            ("%IW78", Address::Ai(7), "%IW78", 78, 2),
            ("%QW68", Address::Aq(2), "%QW68", 68, 2),
            ("Id80", Address::Enc(0), "%ID80", 80, 4),
            ("%ID92", Address::Enc(3), "%ID92", 92, 4),
        ] {
            assert_eq!(text.parse::<Address>(), Ok(address), "{text}");
            assert_eq!(address.to_string(), canonical);
            assert_eq!((address.byte(), address.size()), (byte, size));
            assert_eq!(address.is_input(), canonical.starts_with("%I"));
        }
    }

    #[test]
    fn everything_else_is_refused_with_a_reason() {
        let reason = |text: &str| text.parse::<Address>().unwrap_err().reason;
        for text in [
            "", "%", "%%IX0.0", "IX", "IX0", "IX0.", "IX.0", "IX0.0.0", "IX00.0", "IX0.01",
            "IX+1.0", "IX-0.0", " IX0.0", "IX0.0 ", "IX 0.0", "IW", "IW064", "IW+64", "IW64.0",
            "MW64", "ENC", "%IXé.0", "é", "IW٦٤", "%IB0", "%QB0", "%QD80", "%QD64", "%IL0",
        ] {
            assert_eq!(reason(text), FORM, "{text:?}");
        }
        for text in [
            "IX8.0",
            "IX0.8",
            "QX8.0",
            "QX0.999",
            "IX99999999999999999999.0",
        ] {
            assert_eq!(reason(text), BITS, "{text}");
        }
        for text in ["IW65", "IW80", "QW79", "IW62", "QW99999999999999999999"] {
            assert_eq!(reason(text), ANALOG, "{text}");
        }
        for text in ["ID82", "ID96", "ID76", "ID0", "ENC4", "ENC256"] {
            assert_eq!(reason(text), ENCODERS, "{text}");
        }
        // The addresses of phase 1.
        assert_eq!(reason("%ENC1"), "encoder 1 is %ID84 now");
        assert_eq!(
            "%QW2".parse::<Address>().unwrap_err().to_string(),
            "invalid address \"%QW2\": analog channels are at the even bytes 64 to 78: channel 2 \
             is %QW68 now"
        );
    }

    #[test]
    fn serde_uses_the_text() {
        #[derive(Serialize, Deserialize)]
        struct Holder {
            at: Address,
        }
        let text = toml::to_string(&Holder { at: Address::Aq(2) }).unwrap();
        assert_eq!(text, "at = \"%QW68\"\n");
        assert_eq!(toml::from_str::<Holder>(&text).unwrap().at, Address::Aq(2));
        assert!(toml::from_str::<Holder>("at = \"%QW2\"").is_err());
    }
}
