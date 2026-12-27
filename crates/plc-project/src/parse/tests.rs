use super::*;

fn machine_error(text: &str) -> String {
    machine(text).unwrap_err().to_string()
}

fn tags_error(text: &str) -> String {
    tags(text).unwrap_err().to_string()
}

/// A machine file with one extra line in `[plc]`, at line 3.
fn plc(line: &str) -> String {
    format!("[plc]\nname = \"P\"\n{line}\n")
}

fn slot(slot: u32, module: &str) -> String {
    format!("[[rack.slots]]\nslot = {slot}\nmodule = \"{module}\"\n")
}

fn tag(name: &str, address: &str, data_type: &str) -> String {
    format!("[[tags]]\nname = \"{name}\"\naddress = \"{address}\"\ntype = \"{data_type}\"\n")
}

const MACHINE: &str = r#"# A valid file
[plc]
name = "Test_PLC"
model = "Model"
scan_period_us = 500
fieldbus = "ethercat"
interface = "eth0"
dc_sync0 = true

[[rack.slots]]
slot = 0
module = "IPC-CPU"
part_number = "x"
role = "CPU"
description = "Main – µ"

[[rack.slots]]
slot = 1
module = "EL1008"
address_range = "%IX0.0 .. %IX0.7"
"#;

const TAGS: &str = r#"[[tags]]
name = "In.A"
address = "%IX0.0"
type = "BOOL"
safety = true
comment = "Contact é"

[[tags]]
name = "In.Level"
address = "%IW0"
type = "INT"

[[tags]]
name = "Count"
address = "%ENC1"
type = "INT"

[[tags]]
name = "Setpoint"
type = "REAL"
"#;

#[test]
fn reads_all_fields() {
    let config = machine(MACHINE).unwrap();
    assert_eq!(config.plc.name, "Test_PLC");
    assert_eq!(config.plc.model, "Model");
    assert_eq!(config.plc.scan_period_us, 500);
    assert_eq!(config.plc.fieldbus, "ethercat");
    assert_eq!(config.plc.interface, "eth0");
    assert!(config.plc.dc_sync0);
    assert_eq!(config.slots.len(), 2);
    assert_eq!(config.slots[0].description, "Main – µ");
    assert_eq!(config.slots[1].address_range, "%IX0.0 .. %IX0.7");

    let tags = tags(TAGS).unwrap();
    assert_eq!(tags.len(), 4);
    assert!(tags[0].safety);
    assert_eq!(tags[0].comment, "Contact é");
    assert_eq!(tags[1].data_type, "INT");
    assert_eq!(tags[3].address, "");
}

#[test]
fn fills_in_defaults() {
    let config = machine("[plc]\nname = \"P\"\n[[rack.slots]]\nslot = 3\n").unwrap();
    assert_eq!(
        config.plc,
        PlcConfig {
            name: "P".into(),
            model: String::new(),
            scan_period_us: 1000,
            fieldbus: "sim".into(),
            interface: String::new(),
            dc_sync0: false,
        }
    );
    assert_eq!(config.slots[0].module, "");
    assert_eq!(config.slots[0].description, "");

    let tag = &tags("[[tags]]\nname = \"A\"\ntype = \"BOOL\"\n").unwrap()[0];
    assert!(!tag.safety);
    assert_eq!((tag.address.as_str(), tag.comment.as_str()), ("", ""));
    assert!(tags("").unwrap().is_empty());
}

#[test]
fn accepts_windows_line_endings_and_a_byte_order_mark() {
    let windows = MACHINE.replace('\n', "\r\n");
    assert_eq!(machine(&windows), machine(MACHINE));
    assert!(machine(&format!("\u{feff}{MACHINE}")).is_ok());
    assert_eq!(
        machine_error(&format!("\u{feff}{}", plc("scan_time = 5"))),
        "machine.toml:3: unknown field \"scan_time\""
    );
    assert_eq!(tags(&TAGS.replace('\n', "\r\n")), tags(TAGS));
}

#[test]
fn unknown_keys_name_file_and_line() {
    let text = plc("scan_time = 5");
    let expected = "machine.toml:3: unknown field \"scan_time\"";
    assert_eq!(machine_error(&text), expected);
    assert_eq!(machine_error(&text.replace('\n', "\r\n")), expected);

    for extra in [
        "[program]",
        "[rack]\nsize = 1",
        "[[rack.slots]]\nslot = 0\nx = 1",
    ] {
        let error = machine_error(&plc(extra));
        assert!(error.contains("unknown field"), "{error}");
    }
    assert_eq!(
        tags_error("[[tags]]\nname = \"A\"\ntype = \"BOOL\"\nunit = \"m\"\n"),
        "tags.toml:4: unknown field \"unit\""
    );
    assert!(tags_error("version = 1\n").contains("unknown field \"version\""));
}

#[test]
fn missing_and_wrong_values() {
    assert_eq!(
        machine_error("[plc]\nmodel = \"x\"\n"),
        "machine.toml:1: missing field \"name\""
    );
    assert!(machine_error("").contains("missing field \"plc\""));
    assert_eq!(
        machine_error(&plc("[[rack.slots]]\nmodule = \"x\"")),
        "machine.toml:3: missing field \"slot\""
    );
    assert_eq!(
        tags_error("[[tags]]\nname = \"A\"\n"),
        "tags.toml:1: missing field \"type\""
    );
    for line in ["dc_sync0 = 1", "scan_period_us = -1", "model = 3"] {
        let error = machine_error(&plc(line));
        assert!(error.starts_with("machine.toml:3: "), "{error}");
    }
    let error = machine_error("[plc]\r\nname = \r\n");
    assert!(error.starts_with("machine.toml:2: "), "{error}");
    assert!(!error.contains('\n'), "{error}");
}

#[test]
fn plc_name_must_not_be_empty() {
    assert_eq!(
        machine_error("[plc]\nname = \" \"\n"),
        "machine.toml:2: PLC name is empty"
    );
}

#[test]
fn scan_period_range() {
    for us in [250, 1_000_000] {
        assert!(machine(&plc(&format!("scan_period_us = {us}"))).is_ok());
    }
    for us in [0, 249, 1_000_001] {
        assert_eq!(
            machine_error(&plc(&format!("scan_period_us = {us}"))),
            format!("machine.toml:3: scan_period_us is {us}, it must be 250 to 1000000")
        );
    }
}

#[test]
fn fieldbus_names() {
    for name in FIELDBUSES {
        assert!(machine(&plc(&format!("fieldbus = \"{name}\""))).is_ok());
    }
    assert_eq!(
        machine_error(&plc("fieldbus = \"EtherCAT\"")),
        "machine.toml:3: unknown fieldbus \"EtherCAT\", expected sim, ethercat or modbus"
    );
}

#[test]
fn slot_numbers_are_unique() {
    let good = plc("") + &slot(1, "a") + &slot(0, "b");
    assert!(machine(&good).is_ok());
    let bad = plc("") + &slot(1, "a") + &slot(1, "b");
    assert_eq!(machine_error(&bad), "machine.toml:8: slot 1 is used twice");
}

#[test]
fn safety_terminals_are_refused() {
    for module in ["EL1008", "EL2008", "EL6001", "EK1100", "XEL1904"] {
        assert!(machine(&(plc("") + &slot(1, module))).is_ok(), "{module}");
    }
    for module in [
        "EL1904",
        "el2904",
        "El6900",
        " EL1918",
        "EL1008 / EL1904",
        "EL1008+EL6910",
    ] {
        let error = machine_error(&(plc("") + &slot(1, module)));
        assert!(error.contains("is a safety terminal"), "{error}");
    }
    assert_eq!(
        machine_error(&(plc("") + &slot(2, "EL1904"))),
        "machine.toml:6: slot 2: module \"EL1904\" is a safety terminal. Safety terminals are \
         not supported and must not be read as ordinary I/O"
    );
}

#[test]
fn tag_names_are_unique_and_not_empty() {
    let good = tag("A", "", "BOOL") + &tag("B", "", "BOOL");
    assert!(tags(&good).is_ok());
    let twice = tag("Run", "", "BOOL") + &tag("RUN", "", "INT");
    assert_eq!(
        tags_error(&twice),
        "tags.toml:6: tag name \"RUN\" is used twice (case is ignored)"
    );
    for name in ["", "  "] {
        assert_eq!(
            tags_error(&tag(name, "", "BOOL")),
            "tags.toml:2: tag name is empty"
        );
    }
}

#[test]
fn tag_types() {
    for data_type in ["BOOL", "INT", "REAL"] {
        assert!(tags(&tag("A", "", data_type)).is_ok());
    }
    for data_type in ["bool", "LREAL", ""] {
        assert_eq!(
            tags_error(&tag("A", "%IX0.0", data_type)),
            format!(
                "tags.toml:4: tag \"A\": unknown type {data_type:?}, expected BOOL, INT or REAL"
            )
        );
    }
}

#[test]
fn tag_address_must_fit_the_type() {
    for (address, data_type) in [
        ("%IX7.7", "BOOL"),
        ("%QX0.0", "BOOL"),
        ("%IW7", "INT"),
        ("%QW0", "INT"),
        ("%ENC3", "INT"),
    ] {
        assert!(tags(&tag("A", address, data_type)).is_ok(), "{address}");
    }
    assert_eq!(
        tags_error(&tag("A", "%IX0.0", "INT")),
        "tags.toml:3: tag \"A\": address %IX0.0 is BOOL, but the type is INT"
    );
    assert_eq!(
        tags_error(&tag("A", "%QW1", "REAL")),
        "tags.toml:3: tag \"A\": address %QW1 is INT, but the type is REAL"
    );
    assert_eq!(
        tags_error(&tag("A", "%IW8", "INT")),
        "tags.toml:3: tag \"A\": invalid address \"%IW8\": channel must be 0 to 7"
    );
    for address in ["%MR0", "%IX8.0", "%ENC4", " "] {
        let error = tags_error(&tag("A", address, "INT"));
        assert!(error.contains("invalid address"), "{error}");
    }
}

#[test]
fn all_check_errors_of_a_file_are_reported() {
    let text = "[plc]\nname = \"P\"\nscan_period_us = 1\nfieldbus = \"x\"\n".to_string()
        + &slot(1, "EL1904")
        + &slot(1, "a");
    let error = machine(&text).unwrap_err();
    let lines: Vec<_> = error.problems.iter().map(|p| p.line).collect();
    assert_eq!(lines, [Some(3), Some(4), Some(7), Some(9)], "{error}");
    assert_eq!(error.to_string().lines().count(), 4);

    let text = tag("", "%IX9.0", "WORD") + &tag("B", "%IW0", "BOOL");
    assert_eq!(tags(&text).unwrap_err().problems.len(), 4);
}

/// xorshift64, enough to pick places to damage.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit.max(1) as u64) as usize
    }
}

fn mutate(text: &str, random: &mut Random) -> String {
    const PIECES: [&str; 22] = [
        "[",
        "]",
        "[[",
        "{",
        "}",
        "\"",
        "'",
        "\"\"\"",
        "=",
        ".",
        ",",
        "#",
        "\n",
        "\r",
        "\r\n",
        "%",
        "é",
        "\u{0}",
        "-1",
        "99999999999999999999",
        "[[rack.slots]]\n",
        "[[tags]]\n",
    ];
    let mut chars: Vec<char> = text.chars().collect();
    for _ in 0..=random.below(6) {
        let at = random.below(chars.len() + 1);
        let end = (at + random.below(20)).min(chars.len());
        match random.below(5) {
            0 => drop(chars.drain(at..end)),
            1 => chars.truncate(at),
            2 => {
                let piece = PIECES[random.below(PIECES.len())];
                drop(chars.splice(at..at, piece.chars()));
            }
            3 => {
                let copy = chars[at..end].to_vec();
                let to = random.below(chars.len() + 1);
                drop(chars.splice(to..to, copy));
            }
            _ => {
                if let Some(c) = chars.get_mut(at) {
                    *c = char::from(random.below(128) as u8);
                }
            }
        }
    }
    chars.into_iter().collect()
}

#[test]
fn damaged_files_never_panic() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let windows = MACHINE.replace('\n', "\r\n");
    let mut refused = 0;
    for _ in 0..1000 {
        for text in [MACHINE, &windows] {
            if let Err(e) = machine(&mutate(text, &mut random)) {
                assert!(!e.to_string().is_empty());
                refused += 1;
            }
        }
        if let Err(e) = tags(&mutate(TAGS, &mut random)) {
            assert!(!e.to_string().is_empty());
            refused += 1;
        }
        let address = mutate("%IX0.0 %QW7 %ENC3", &mut random);
        for part in address.split(' ') {
            if let Ok(parsed) = part.parse::<Address>() {
                assert_eq!(parsed.to_string().parse(), Ok(parsed));
            }
        }
    }
    assert!(refused > 500, "{refused}");
}

#[test]
fn deep_nesting_is_an_error() {
    let text = format!("a = {}{}", "[".repeat(100_000), "]".repeat(100_000));
    assert!(machine(&text).is_err());
    let text = format!("a = {}", "{a=".repeat(100_000));
    assert!(tags(&text).is_err());
    let text = format!("{}a = 1", "a.".repeat(100_000));
    assert!(machine(&text).is_err());
}
