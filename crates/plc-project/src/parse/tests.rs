use super::*;
use crate::tasks::NAME;
use crate::{Task, TaskProgram};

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

[limits]
steps_per_slice = 5000

[[tasks]]
name = "fast"
every_ms = 0.5
programs = ["Main"]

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
address = "%IW64"
type = "INT"

[[tags]]
name = "Count"
address = "%ID84"
type = "DINT"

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
    let text = "[plc]\nname = \"P\"\n[[rack.slots]]\nslot = 0\nmodule = \"CPU\"\n";
    let config = machine(text).unwrap();
    assert_eq!(
        config.plc,
        PlcConfig {
            name: "P".into(),
            model: String::new(),
            scan_period_us: 1000,
            fieldbus: "sim".into(),
            interface: String::new(),
            dc_sync0: false,
            after_bus_fault: AfterBusFault::Stay,
        }
    );
    assert_eq!(config.slots[0].description, "");
    assert_eq!(config.slots[0].vendor_id, None);
    assert_eq!(config.slots[0].product_code, None);
    assert_eq!(config.slots[0].revision, None);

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
fn what_happens_after_a_bus_fault() {
    for (text, expected) in [
        ("stay", AfterBusFault::Stay),
        ("restart", AfterBusFault::Restart),
    ] {
        let config = machine(&plc(&format!("after_bus_fault = \"{text}\""))).unwrap();
        assert_eq!(config.plc.after_bus_fault, expected);
    }
    assert_eq!(
        machine_error(&plc("after_bus_fault = \"retry\"")),
        "machine.toml:3: after_bus_fault is \"retry\", expected \"stay\" or \"restart\""
    );
}

#[test]
fn slot_numbers_are_unique() {
    let good = plc("") + &slot(1, "EL1008") + &slot(0, "CPU");
    assert!(machine(&good).is_ok());
    let bad = plc("") + &slot(0, "CPU") + &slot(1, "EL1008") + &slot(1, "EL1008");
    assert_eq!(machine_error(&bad), "machine.toml:11: slot 1 is used twice");
}

#[test]
fn safety_terminals_are_refused() {
    for module in ["EL6001", "XEL1904"] {
        let error = rack_error(&[module]);
        assert!(!error.contains("safety"), "{error}");
    }
    for module in [
        "EL1904",
        "el2904",
        "El6900",
        " EL1918",
        "EL1008 / EL1904",
        "EL1008+EL6910",
    ] {
        let error = rack_error(&[module]);
        assert!(error.contains("is a safety terminal"), "{error}");
    }
    assert_eq!(
        rack_error(&["EL1904"]),
        "machine.toml:9: slot 1: module \"EL1904\" is a safety terminal. Safety terminals are \
         not supported and must not be read as ordinary I/O"
    );
}

/// The CPU in slot 0, then the modules; `fieldbus` is at line 3.
fn rack(fieldbus: &str, modules: &[&str]) -> String {
    let mut text = plc(&format!("fieldbus = \"{fieldbus}\""));
    for (number, module) in (0..).zip(std::iter::once(&"IPC-CPU").chain(modules)) {
        text += &slot(number, module);
    }
    text
}

fn rack_error(modules: &[&str]) -> String {
    machine_error(&rack("sim", modules))
}

#[test]
fn only_couplers_without_own_io_are_couplers() {
    for coupler in [
        "EK1100",
        "ek1101",
        "EK1101-0080",
        "EK1110",
        "EK1122",
        "EK1521",
        "EK1541",
    ] {
        assert!(machine(&rack("ethercat", &[coupler])).is_ok(), "{coupler}");
    }
    for module in [
        "EK1814",
        "EK1818",
        "EK1828",
        "EK1200",
        "EK1100-0030",
        "EK1101-0008",
    ] {
        let error = rack_error(&[module]);
        assert!(
            error.contains("is not known") && error.contains("EK1101-0080"),
            "{error}"
        );
    }
    for module in ["EK1914", "EK1960", "ek1914-0000", "EL1008 / EK1960"] {
        let error = rack_error(&[module]);
        assert!(error.contains("is a safety terminal"), "{error}");
        assert_eq!(error.lines().count(), 1, "{error}");
    }
}

#[test]
fn only_plain_digital_terminals_have_variants() {
    for module in ["EL1008-0010", "EL2809-0015"] {
        assert!(machine(&rack("ethercat", &[module])).is_ok(), "{module}");
    }
    for module in [
        "EL1008-",
        "EL1008-X",
        "EL3004-0010",
        "EL4004-0010",
        "EL5101-0010",
        "EL5001-0011",
    ] {
        let error = rack_error(&[module]);
        assert!(error.contains("is not known"), "{error}");
    }
}

#[test]
fn a_module_has_to_be_known() {
    let text = rack_error(&["EL9999", "EL1008 / EL2008", ""]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3, "{text}");
    assert!(lines[0].starts_with("machine.toml:9: slot 1: module \"EL9999\" is not known"));
    assert!(lines[2].starts_with("machine.toml:15: slot 3: module \"\""));
    let missing = plc("") + "[[rack.slots]]\nslot = 0\n";
    assert!(machine_error(&missing).starts_with("machine.toml:5: slot 0: module \"\""));
}

#[test]
fn slots_count_up_from_the_cpu_without_gaps() {
    let text = plc("") + &slot(0, "CPU") + &slot(2, "EL1008") + &slot(3, "EL1008");
    assert_eq!(
        machine_error(&text),
        "machine.toml:8: slot 2: slot 1 is missing, slot numbers count up from 0 without gaps"
    );
    let no_cpu = plc("") + &slot(1, "EL1008");
    assert!(machine_error(&no_cpu).contains("slot 0 is missing"));
    assert!(machine_error(&(plc("") + &slot(0, "EL1008"))).contains("is not a CPU"));
    assert!(rack_error(&["CPU"]).contains("slot 1: the CPU belongs in slot 0"));
    assert!(machine(&plc("")).is_ok(), "an empty rack");
}

#[test]
fn the_rack_has_to_fit_in_the_process_image() {
    let cases: [(&[&str], &str); 6] = [
        (
            &["EL1809"; 5],
            "slot 5: EL1809 does not fit. The PLC has 8 digital input bytes",
        ),
        (&["EL2809"; 5], "8 digital output bytes"),
        (
            &["EL3004"; 3],
            "slot 3: EL3004 does not fit. The PLC has 8 analog inputs, and 8",
        ),
        (&["EL4004"; 3], "8 analog outputs"),
        (&["EL5101"; 5], "4 encoders"),
        (&["CiA402"; 3], "2 drives"),
    ];
    for (modules, expected) in cases {
        let error = rack_error(modules);
        assert!(error.contains(expected), "{error}");
    }
    assert!(machine(&rack("sim", &["EL1809"; 4])).is_ok());
}

#[test]
fn modules_have_to_fit_the_fieldbus_of_the_project() {
    let modbus = |address: &str| {
        rack("modbus", &["Modbus TCP"]) + &format!("address_range = \"{address}\"\n")
    };
    assert!(machine(&modbus("10.0.0.5:502")).is_ok());
    for address in ["", "plc:502", "10.0.0.5"] {
        let error = machine_error(&modbus(address));
        assert!(error.contains("expected IP:PORT"), "{error}");
    }
    let error = machine_error(&rack("modbus", &["EK1100"]));
    assert!(
        error.contains("slot 1: EK1100 is an EtherCAT module, but the fieldbus is modbus"),
        "{error}"
    );
    let text = rack("ethercat", &["Modbus"]) + "address_range = \"10.0.0.5:502\"\n";
    let error = machine_error(&text);
    assert!(
        error.contains("slot 1 is a Modbus device, but the fieldbus is ethercat"),
        "{error}"
    );
    let device =
        "[[rack.slots]]\nslot = 2\nmodule = \"Modbus\"\naddress_range = \"10.0.0.6:502\"\n";
    let error = machine_error(&(modbus("10.0.0.5:502") + device));
    assert!(error.contains("only one is supported"), "{error}");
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
    for data_type in TAG_TYPES {
        assert!(tags(&tag("A", "", data_type)).is_ok());
    }
    for data_type in ["bool", "LTIME", "Mode", ""] {
        let error = tags_error(&tag("A", "%IX0.0", data_type));
        let start =
            format!("tags.toml:4: tag \"A\": unknown type {data_type:?}, expected one of BOOL, ");
        assert!(error.starts_with(&start), "{error}");
    }
}

#[test]
fn tag_address_must_fit_the_type() {
    for (address, data_type) in [
        ("%IX7.7", "BOOL"),
        ("%QX0.0", "BOOL"),
        ("%IW78", "INT"),
        ("%QW64", "INT"),
        ("%ID92", "DINT"),
    ] {
        assert!(tags(&tag("A", address, data_type)).is_ok(), "{address}");
    }
    assert_eq!(
        tags_error(&tag("A", "%IX0.0", "INT")),
        "tags.toml:3: tag \"A\": address %IX0.0 is BOOL, but the type is INT"
    );
    assert_eq!(
        tags_error(&tag("A", "%QW66", "REAL")),
        "tags.toml:3: tag \"A\": address %QW66 is INT, but the type is REAL"
    );
    assert_eq!(
        tags_error(&tag("A", "%ENC0", "INT")),
        "tags.toml:3: tag \"A\": invalid address \"%ENC0\": encoder 0 is %ID80 now"
    );
    for address in ["%MR0", "%IX8.0", "%IW8", "%ID81", " "] {
        let error = tags_error(&tag("A", address, "INT"));
        assert!(error.contains("invalid address"), "{error}");
    }
}

#[test]
fn all_check_errors_of_a_file_are_reported() {
    let text = "[plc]\nname = \"P\"\nscan_period_us = 1\nfieldbus = \"x\"\n".to_string()
        + &slot(0, "CPU")
        + &slot(1, "EL1904")
        + &slot(1, "a");
    let error = machine(&text).unwrap_err();
    let lines: Vec<_> = error.problems.iter().map(|p| p.line).collect();
    assert_eq!(
        lines,
        [Some(3), Some(4), Some(10), Some(12), Some(13)],
        "{error}"
    );
    assert_eq!(error.to_string().lines().count(), 5);

    let text = tag("", "%IX9.0", "WORDS") + &tag("B", "%IW64", "BOOL");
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

#[test]
fn limits_of_the_program() {
    let limits = |lines: &str| {
        let config = machine(&format!("{}[limits]\n{lines}\n", plc("")))?;
        let l = config.limits;
        let steps = (l.steps_per_scan, l.steps_per_slice);
        Ok::<_, ProjectError>((l.memory_kib, steps, l.call_memory_kib))
    };
    let default = (1_024, (1_000_000, 100_000), 64);
    assert_eq!(machine(&plc("")).unwrap().limits, Limits::default());
    assert_eq!(limits("").unwrap(), default);
    let lowest = "memory_kib = 64\nsteps_per_scan = 1_000\nsteps_per_slice = 1000\n\
                  call_memory_kib = 16";
    assert_eq!(limits(lowest).unwrap(), (64, (1_000, 1_000), 16));
    let highest = "memory_kib = 16384\nsteps_per_scan = 100_000_000\n\
                   steps_per_slice = 100_000_000\ncall_memory_kib = 1024";
    let most = 100_000_000;
    assert_eq!(limits(highest).unwrap(), (16_384, (most, most), 1_024));

    let wrong = "memory_kib = 63\nsteps_per_scan = 999\nsteps_per_slice = 999\n\
                 call_memory_kib = 15";
    assert_eq!(
        limits(wrong).unwrap_err().to_string(),
        "machine.toml:5: memory_kib is 63, it must be 64 to 16384\n\
         machine.toml:6: steps_per_scan is 999, it must be 1000 to 100000000\n\
         machine.toml:7: steps_per_slice is 999, it must be 1000 to 100000000\n\
         machine.toml:8: call_memory_kib is 15, it must be 16 to 1024"
    );
    for lines in [
        "memory_kib = 16385",
        "steps_per_scan = 100000001",
        "steps_per_slice = 100000001",
        "call_memory_kib = 1025",
        "memory_kib = -1",
        "memory_kib = 1.5",
        "stack = 5",
    ] {
        let error = limits(lines).unwrap_err().to_string();
        assert!(error.starts_with("machine.toml:5: "), "{error}");
    }
}

#[test]
fn safe_outputs_are_parsed_and_validated() {
    let safe = |lines: &str| machine(&format!("{}[safe_outputs]\n{lines}\n", plc("")));
    assert!(machine(&plc("")).unwrap().safe_outputs.is_empty());
    assert!(safe("").unwrap().safe_outputs.is_empty());

    let found =
        safe("\"%QX0.1\" = true\n\"%QX0.3\" = false\n\"%QW64\" = 1000\n\"%QW66\" = -500").unwrap();
    assert_eq!(
        found.safe_outputs,
        vec![
            SafeOutput {
                address: Address::Dq { byte: 0, bit: 1 },
                value: SafeValue::Bool(true),
            },
            SafeOutput {
                address: Address::Dq { byte: 0, bit: 3 },
                value: SafeValue::Bool(false),
            },
            SafeOutput {
                address: Address::Aq(0),
                value: SafeValue::Int(1000),
            },
            SafeOutput {
                address: Address::Aq(1),
                value: SafeValue::Int(-500),
            },
        ]
    );

    // Rejects inputs, wrong types, out-of-range analog values, unknown addresses, and duplicates.
    for line in [
        "\"%IX0.0\" = true",
        "\"%IW64\" = 10",
        "\"%ID80\" = 0",
        "\"%QX0.0\" = 1",
        "\"%QW64\" = true",
        "\"%QW64\" = 40000",
        "\"%QW64\" = -40000",
        "\"%QX9.0\" = true",
        "\"%QX0.1\" = true\n\"qx0.1\" = false",
    ] {
        let error = safe(line).unwrap_err().to_string();
        assert!(error.starts_with("machine.toml:"), "{line} -> {error}");
    }
}

#[test]
fn format_version_defaults_to_current_and_rejects_unsupported_versions() {
    assert_eq!(machine(&plc("")).unwrap().format_version, FORMAT_VERSION);
    assert_eq!(
        machine(&format!("format_version = 1\n{}", plc("")))
            .unwrap()
            .format_version,
        1
    );
    assert!(tags("format_version = 1\n").unwrap().is_empty());

    for bad in [0u32, 2, 99] {
        let err = machine_error(&format!("format_version = {bad}\n{}", plc("")));
        assert_eq!(
            err,
            format!("machine.toml:1: format_version is {bad}, this tool supports format version {FORMAT_VERSION}")
        );
        let err = tags_error(&format!("format_version = {bad}\n"));
        assert_eq!(
            err,
            format!("tags.toml:1: format_version is {bad}, this tool supports format version {FORMAT_VERSION}")
        );
    }
}

#[test]
fn rack_slot_identity_fields_parse_hex_and_decimal_and_default_to_none() {
    let text = r#"[plc]
name = "P"
fieldbus = "ethercat"

[[rack.slots]]
slot = 0
module = "IPC-CPU"

[[rack.slots]]
slot = 1
module = "EK1100"

[[rack.slots]]
slot = 2
module = "EL1008"
vendor_id = 0x00000002
product_code = 0x03F03052
revision = 0x00120000

[[rack.slots]]
slot = 3
module = "EL2008"
vendor_id = 2
product_code = 131608658
revision = 4294967295
"#;
    let config = machine(text).unwrap();
    assert_eq!(config.slots.len(), 4);
    assert_eq!(
        (
            config.slots[1].vendor_id,
            config.slots[1].product_code,
            config.slots[1].revision
        ),
        (None, None, None)
    );
    assert_eq!(config.slots[2].vendor_id, Some(0x0000_0002));
    assert_eq!(config.slots[2].product_code, Some(0x03F0_3052));
    assert_eq!(config.slots[2].revision, Some(0x0012_0000));
    assert_eq!(config.slots[3].vendor_id, Some(2));
    assert_eq!(config.slots[3].product_code, Some(131_608_658));
    assert_eq!(config.slots[3].revision, Some(u32::MAX));

    for bad in [
        "vendor_id = -1",
        "product_code = 4294967296",
        "revision = \"0x12\"",
    ] {
        let invalid = format!(
            "{}{}{}{bad}\n",
            plc("fieldbus = \"ethercat\""),
            slot(0, "CPU"),
            slot(1, "EL1008")
        );
        let err = machine_error(&invalid);
        assert!(err.starts_with("machine.toml:"), "{bad} -> {err}");
    }
}

/// 100 steps for each microsecond.
#[test]
fn the_slice_follows_the_scan_time() {
    for (us, steps) in [(250, 25_000), (1_000, 100_000), (1_000_000, 100_000_000)] {
        let config = machine(&plc(&format!("scan_period_us = {us}"))).unwrap();
        assert_eq!(config.limits.steps_per_slice, steps);
    }
}

fn task(name: &str, every_ms: &str, programs: &str) -> String {
    format!("[[tasks]]\nname = \"{name}\"\nevery_ms = {every_ms}\nprograms = [{programs}]\n")
}

/// The tasks start at line 4.
fn tasks_error(us: u32, tasks: &str) -> String {
    machine_error(&format!(
        "{}{tasks}",
        plc(&format!("scan_period_us = {us}"))
    ))
}

// R-16.1.3
#[test]
fn tasks_have_a_name_a_time_and_programs() {
    let two = task("fast", "1", r#""Main""#) + &task("slow", "100.0", r#""Vision", "Recipes""#);
    let tasks = machine(&(plc("") + &two)).unwrap().tasks;
    let program = |name: &str, line| TaskProgram {
        name: name.to_string(),
        line,
    };
    let task = |name: &str, every_scans, programs, line| Task {
        name: name.to_string(),
        every_scans,
        programs,
        line,
    };
    let expected = [
        task("fast", 1, vec![program("Main", 7)], 5),
        task(
            "slow",
            100,
            vec![program("Vision", 11), program("Recipes", 11)],
            9,
        ),
    ];
    assert_eq!(tasks, expected);
    assert_eq!(machine(&plc("")).unwrap().tasks, []);
}

// R-16.1.4
#[test]
fn every_ms_is_a_number_of_scans() {
    let every = |us: u32, ms: &str| {
        let text = plc(&format!("scan_period_us = {us}")) + &task("t", ms, r#""Main""#);
        machine(&text).map(|config| config.tasks[0].every_scans)
    };
    for (us, ms, scans) in [
        (250, "0.25", 1),
        (250, "0.5", 2),
        (300, "2.7", 9),
        (1_000, "3600000", 3_600_000),
        (250, "3_600_000.0", 14_400_000),
        (1_000_000, "1000", 1),
    ] {
        assert_eq!(every(us, ms), Ok(scans), "{us} {ms}");
    }
    // Every number of microseconds that can be written.
    for us in (250..200_000).step_by(37) {
        let ms = format!("{}.{:03}", us / 1_000, us % 1_000);
        assert_eq!(every(us, &ms), Ok(1), "{ms}");
    }
    for (us, ms, text) in [
        (
            1_000,
            "1.5",
            "a multiple of the scan time of 1 ms, such as 1 or 2",
        ),
        (
            250,
            "0.3",
            "a multiple of the scan time of 0.25 ms, such as 0.25 or 0.5",
        ),
        (
            300,
            "1",
            "a multiple of the scan time of 0.3 ms, such as 0.9 or 1.2",
        ),
        (
            7_000,
            "3600000",
            "a multiple of the scan time of 7 ms, such as 3599995",
        ),
        (
            1_000,
            "1.0000001",
            "a multiple of the scan time of 1 ms, such as 1 or 2",
        ),
        (1_000, "0.5", "1 (the scan time) to 3600000"),
        (1_000, "0", "1 (the scan time) to 3600000"),
        (1_000, "-5", "1 (the scan time) to 3600000"),
        (1_000, "3600001", "1 (the scan time) to 3600000"),
        (1_000, "nan", "1 (the scan time) to 3600000"),
        (1_000, "inf", "1 (the scan time) to 3600000"),
    ] {
        let error = every(us, ms).unwrap_err().to_string();
        let start = "machine.toml:6: task \"t\": every_ms is ";
        assert!(error.starts_with(start) && error.ends_with(text), "{error}");
    }
    let error = tasks_error(1_000, &task("t", "\"1\"", r#""Main""#));
    assert!(error.starts_with("machine.toml:6: "), "{error}");
    assert!(error.contains("a number of milliseconds"), "{error}");
    // Only the scan time is wrong. Nobody knows of what the time must be a multiple.
    let error = tasks_error(0, &task("t", "1", r#""Main""#));
    assert_eq!(
        error,
        "machine.toml:3: scan_period_us is 0, it must be 250 to 1000000"
    );
}

#[test]
fn mistakes_in_tasks_have_their_line() {
    let main = r#""Main""#;
    let all = [
        task("fast", "1", r#""Main", "main""#),
        task("FAST", "2", r#""MAIN", "2nd""#),
        task("", "3", ""),
    ];
    assert_eq!(
        tasks_error(1_000, &all.concat()),
        format!(
            "machine.toml:7: program main stands in the tasks twice (case is ignored)\n\
             machine.toml:9: task name \"FAST\" is used twice (case is ignored)\n\
             machine.toml:11: program MAIN stands in the tasks twice (case is ignored)\n\
             machine.toml:11: program name \"2nd\": {NAME}\n\
             machine.toml:13: task name \"\": {NAME}\n\
             machine.toml:15: task \"\" has no program"
        )
    );
    for (name, is_right) in [
        ("_a", true),
        ("a__b", true),
        ("a_", true),
        ("_", false),
        ("a b", false),
        ("é", false),
        ("a-b", false),
        (&"a".repeat(128), true),
        (&"a".repeat(129), false),
    ] {
        let found = machine(&(plc("") + &task(name, "1", main)));
        assert_eq!(found.is_ok(), is_right, "{name}");
    }

    let many = |count: usize| -> String {
        let one = |n| task(&format!("t{n}"), "1", &format!("\"P{n}\""));
        (0..count).map(one).collect()
    };
    assert_eq!(machine(&(plc("") + &many(16))).unwrap().tasks.len(), 16);
    let error = tasks_error(1_000, &many(17));
    let last = 4 + 16 * 4 + 1;
    assert_eq!(
        error,
        format!("machine.toml:{last}: task \"t16\" is one too many, there are at most 16")
    );
    let programs = |count: usize| {
        let names: Vec<_> = (0..count).map(|n| format!("\"P{n}\"")).collect();
        task("t", "1", &names.join(", "))
    };
    assert!(machine(&(plc("") + &programs(64))).is_ok());
    let error = tasks_error(1_000, &programs(65));
    assert_eq!(
        error,
        "machine.toml:7: program P64 is one too many, there are at most 64"
    );

    for lines in ["name = \"a\"", "name = \"a\"\nevery_ms = 1", "every_us = 5"] {
        let error = tasks_error(1_000, &format!("[[tasks]]\n{lines}\n"));
        assert!(error.starts_with("machine.toml:"), "{error}");
    }
}

#[test]
fn each_program_stands_in_one_task() {
    let two = task("fast", "1", r#""Main""#) + &task("slow", "9", r#""Vision", "Recipe""#);
    let config = machine(&(plc("") + &two)).unwrap();
    let check = |programs: &[&str]| -> Vec<String> {
        let problems = config.check_programs(programs);
        problems.iter().map(ToString::to_string).collect()
    };
    assert_eq!(check(&["VISION", "main", "Recipe"]), [""; 0]);
    assert_eq!(
        check(&["Main", "Vision", "Recipes"]),
        [
            "machine.toml:11: there is no PROGRAM Recipe in src",
            "machine.toml:5: PROGRAM Recipes stands in no task, so it would never run",
        ]
    );
    let without = machine(&plc("")).unwrap();
    assert_eq!(without.check_programs(&["A", "B"]), []);
}
