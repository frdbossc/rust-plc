use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// A place in the process image. Serialized as text, such as `"%IX0.0"`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Address {
    /// `%IXb.n`, byte and bit 0 to 7.
    Di { byte: u8, bit: u8 },
    /// `%QXb.n`, byte and bit 0 to 7.
    Dq { byte: u8, bit: u8 },
    /// `%IWc`, channel 0 to 7.
    Ai(u8),
    /// `%QWc`, channel 0 to 7.
    Aq(u8),
    /// `%ENCc`, encoder 0 to 3.
    Enc(u8),
}

/// Why a text is not an address.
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

const FORM: &str = "expected %IXb.n, %QXb.n, %IWc, %QWc or %ENCc";

/// A decimal number without sign, spaces or leading zeros, at most `max`.
fn number(text: &str, max: u8, range: &'static str) -> Result<u8, &'static str> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if !digits || (text.len() > 1 && text.starts_with('0')) {
        return Err(FORM);
    }
    match text.parse::<u8>() {
        Ok(n) if n <= max => Ok(n),
        _ => Err(range),
    }
}

fn bit_address(text: &str) -> Result<(u8, u8), &'static str> {
    let (byte, bit) = text.split_once('.').ok_or(FORM)?;
    let range = "byte and bit must be 0 to 7";
    Ok((number(byte, 7, range)?, number(bit, 7, range)?))
}

fn parse(text: &str) -> Result<Address, &'static str> {
    let upper = text.strip_prefix('%').unwrap_or(text).to_ascii_uppercase();
    let channel = "channel must be 0 to 7";
    if let Some(rest) = upper.strip_prefix("IX") {
        bit_address(rest).map(|(byte, bit)| Address::Di { byte, bit })
    } else if let Some(rest) = upper.strip_prefix("QX") {
        bit_address(rest).map(|(byte, bit)| Address::Dq { byte, bit })
    } else if let Some(rest) = upper.strip_prefix("IW") {
        number(rest, 7, channel).map(Address::Ai)
    } else if let Some(rest) = upper.strip_prefix("QW") {
        number(rest, 7, channel).map(Address::Aq)
    } else if let Some(rest) = upper.strip_prefix("ENC") {
        number(rest, 3, "encoder must be 0 to 3").map(Address::Enc)
    } else {
        Err(FORM)
    }
}

impl FromStr for Address {
    type Err = AddressError;

    /// Ignores case. The `%` is optional.
    fn from_str(text: &str) -> Result<Address, AddressError> {
        parse(text).map_err(|reason| AddressError {
            text: text.to_string(),
            reason: reason.to_string(),
        })
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Address::Di { byte, bit } => write!(f, "%IX{byte}.{bit}"),
            Address::Dq { byte, bit } => write!(f, "%QX{byte}.{bit}"),
            Address::Ai(ch) => write!(f, "%IW{ch}"),
            Address::Aq(ch) => write!(f, "%QW{ch}"),
            Address::Enc(ch) => write!(f, "%ENC{ch}"),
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
    fn parses_and_prints_canonical_form() {
        let cases = [
            ("%IX0.0", Address::Di { byte: 0, bit: 0 }, "%IX0.0"),
            ("ix7.7", Address::Di { byte: 7, bit: 7 }, "%IX7.7"),
            ("%qX3.4", Address::Dq { byte: 3, bit: 4 }, "%QX3.4"),
            ("iw0", Address::Ai(0), "%IW0"),
            ("%QW7", Address::Aq(7), "%QW7"),
            ("Enc3", Address::Enc(3), "%ENC3"),
        ];
        for (text, address, canonical) in cases {
            assert_eq!(text.parse::<Address>(), Ok(address), "{text}");
            assert_eq!(address.to_string(), canonical);
            assert_eq!(canonical.parse::<Address>(), Ok(address));
        }
    }

    #[test]
    fn rejects_bad_text() {
        let bad = [
            "", "%", "%%IX0.0", "IX", "IX0", "IX0.", "IX.0", "IX0.0.0", "IX00.0", "IX0.01",
            "IX+1.0", "IX-0.0", " IX0.0", "IX0.0 ", "IX 0.0", "IW", "IW01", "IW+1", "IW0.0", "MW0",
            "ENC", "%IXé.0", "é", "IW١",
        ];
        for text in bad {
            let error = text.parse::<Address>().unwrap_err();
            assert_eq!(error.reason, FORM, "{text:?}");
        }
    }

    #[test]
    fn rejects_out_of_range() {
        for text in [
            "IX8.0",
            "IX0.8",
            "QX8.0",
            "QX0.999",
            "IW8",
            "QW8",
            "ENC4",
            "IW99999999999999999999",
        ] {
            let error = text.parse::<Address>().unwrap_err();
            assert!(error.reason.contains("must be 0 to"), "{text}: {error}");
        }
        assert_eq!(
            "%ENC4".parse::<Address>().unwrap_err().to_string(),
            r#"invalid address "%ENC4": encoder must be 0 to 3"#
        );
    }

    #[test]
    fn serde_uses_the_text_form_and_checks_ranges() {
        #[derive(Serialize, Deserialize)]
        struct Holder {
            at: Address,
        }
        let text = toml::to_string(&Holder { at: Address::Aq(2) }).unwrap();
        assert_eq!(text, "at = \"%QW2\"\n");
        assert_eq!(toml::from_str::<Holder>(&text).unwrap().at, Address::Aq(2));
        assert!(toml::from_str::<Holder>("at = \"%QW9\"").is_err());
    }
}
