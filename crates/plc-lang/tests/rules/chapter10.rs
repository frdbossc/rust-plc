//! Addresses.

use plc_lang::v2::lexer::TokenKind;
use plc_lang::v2::literal::{self, Address, AddressSize};
use plc_vm::v2::memory::Area;

use crate::support::*;

fn refused(code: &str, texts: &[&str]) {
    for text in texts {
        assert_eq!(lexer_errors(text), [(code, 1)], "{text}");
        assert_eq!(tokens(text), [(TokenKind::Bad, *text)], "{text}");
    }
}

// R-10.1.1
#[test]
fn the_form_of_an_address() {
    use AddressSize::*;
    for (text, area, size, byte, bit) in [
        ("%IB0", Area::Input, Byte, 0, 0),
        ("%QW64", Area::Output, Word, 64, 0),
        ("%IX0.3", Area::Input, Bit, 0, 3),
        ("%I0.3", Area::Input, Bit, 0, 3),
        ("%Q7.7", Area::Output, Bit, 7, 7),
        ("%id80", Area::Input, Double, 80, 0),
    ] {
        let address = Address {
            area,
            size,
            byte,
            bit,
        };
        assert_eq!(literal::address(text), Ok(address), "{text}");
        assert_eq!(tokens(text), [(TokenKind::Address, text)]);
    }
    refused(
        "E0103",
        &[
            "%IW64.3", "%IX0", "%I0", "%IX0.8", "%IX00.1", "%IX0.01", "%IW064", "%IX", "%I", "%IB",
            "%XB0", "%IX0.0.0", "%IW0x", "%IB0_1",
        ],
    );
}

// R-10.1.3
#[test]
fn addresses_that_are_not_supported() {
    refused(
        "E0204",
        &[
            "%MW0", "%MX0.0", "%M0.0", "%IL0", "%QL64", "%I*", "%QX*", "%IW*",
        ],
    );
}

// R-10.4.1
#[test]
fn addresses_that_exist() {
    for byte in 0..200 {
        let exists = |bytes: std::ops::Range<u32>, last: u32| {
            bytes.clone().all(|b| b < 8 || (64..last).contains(&b))
        };
        for (letter, last) in [('I', 96), ('Q', 80)] {
            for (size, len) in [('B', 1), ('W', 2), ('D', 4)] {
                let text = format!("%{letter}{size}{byte}");
                let expected = exists(byte..byte + len, last);
                assert_eq!(literal::address(&text).is_ok(), expected, "{text}");
            }
            let text = format!("%{letter}X{byte}.7");
            assert_eq!(
                literal::address(&text).is_ok(),
                exists(byte..byte + 1, last)
            );
        }
    }
    refused(
        "E0104",
        &[
            "%IX8.0",
            "%IW7",
            "%ID6",
            "%QB80",
            "%IB99999999999",
            "%ID4294967295",
        ],
    );
    assert_eq!(lexer_errors("%IW65"), []);
}

// R-10.2.1
#[test]
fn the_type_of_an_address_without_a_name() {
    for (address, ty) in [
        ("%IX0.0", "BOOL"),
        ("%I0.0", "BOOL"),
        ("%IB0", "BYTE"),
        ("%IW64", "WORD"),
        ("%ID80", "DWORD"),
        ("%QW64", "WORD"),
    ] {
        assert_eq!(type_of("", address), ty, "{address}");
    }
    let variables = "i : INT; r AT %IW64 : INT; f AT %QD64 : REAL; d : DINT;";
    refused_in(
        variables,
        "E0401",
        &["i := %IW64 * 2;", "i := %IW64;", "%QW64 := i;"],
    );
    accepted_in(
        variables,
        &[
            "i := r * 2;",
            "i := WORD_TO_INT(%IW64);",
            "%QW64 := INT_TO_WORD(i);",
            "f := 1.5;",
            "%QD64 := 16#FF;",
        ],
    );
}
