//! Safe plain-text project file reader/writer (`project/*.toml` & `preferences.json`).
//!
//! Restricts file access strictly to the allowlisted files inside `project/`
//! so the Workbench and CLI can inspect and save plain-text configs safely.

use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use plc_fieldbus::{
    AnalogChannelFormat, AnalogSlaveMapping, DriveSlaveMapping, EncoderFormat, EncoderSlaveMapping,
    EtherCatConfig, IoSlaveMapping, ModbusTcpConfig,
};

use crate::json::{escape_json, JsonValue};

const ALLOWED_FILES: &[&str] = &[
    "main.st",
    "program.toml",
    "machine.toml",
    "tags.toml",
    "watch_table.toml",
    "preferences.json",
];

static OVERRIDE_PROJECT_DIR: OnceLock<Mutex<Option<PathBuf>>> = OnceLock::new();

/// Sets the active PLC project directory (called by `--project <DIR>` on startup).
pub fn set_project_dir(path: PathBuf) {
    let lock = OVERRIDE_PROJECT_DIR.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    *guard = Some(path);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlcConfig {
    pub name: String,
    pub model: String,
    pub scan_period_us: u64,
    pub fieldbus: String,
    pub interface: String,
    pub dc_sync0: bool,
}

impl Default for PlcConfig {
    fn default() -> Self {
        Self {
            name: "Packaging_Cell_1".into(),
            model: "Linux PREEMPT_RT Soft-PLC (x86_64)".into(),
            scan_period_us: 1000,
            fieldbus: "ethercat".into(),
            interface: "enp2s0".into(),
            dc_sync0: true,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RackSlotConfig {
    pub slot: usize,
    pub module: String,
    pub part_number: String,
    pub role: String,
    pub address_range: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineConfig {
    pub plc: PlcConfig,
    pub slots: Vec<RackSlotConfig>,
}

fn unquote_toml_str(raw: &str) -> String {
    let s = raw.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = &s[1..s.len() - 1];
        inner.replace("\\\"", "\"").replace("\\\\", "\\")
    } else {
        s.to_string()
    }
}

fn escape_toml_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

pub fn parse_machine_toml(raw: &str) -> MachineConfig {
    let mut cfg = MachineConfig {
        plc: PlcConfig::default(),
        slots: Vec::new(),
    };

    #[derive(PartialEq, Eq)]
    enum Section {
        None,
        Plc,
        Slot,
    }
    let mut section = Section::None;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "[plc]" {
            section = Section::Plc;
            continue;
        }
        if trimmed == "[[rack.slots]]" {
            section = Section::Slot;
            let idx = cfg.slots.len();
            cfg.slots.push(RackSlotConfig {
                slot: idx,
                module: String::new(),
                part_number: String::new(),
                role: String::new(),
                address_range: String::new(),
                description: String::new(),
            });
            continue;
        }
        if trimmed.starts_with('[') {
            section = Section::None;
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match section {
            Section::Plc => match key {
                "name" => cfg.plc.name = unquote_toml_str(val),
                "model" => cfg.plc.model = unquote_toml_str(val),
                "scan_period_us" => {
                    if let Ok(n) = val.parse::<u64>() {
                        cfg.plc.scan_period_us = n;
                    }
                }
                "fieldbus" => cfg.plc.fieldbus = unquote_toml_str(val),
                "interface" => cfg.plc.interface = unquote_toml_str(val),
                "dc_sync0" => cfg.plc.dc_sync0 = val == "true",
                _ => {}
            },
            Section::Slot => {
                if let Some(slot) = cfg.slots.last_mut() {
                    match key {
                        "slot" => {
                            if let Ok(n) = val.parse::<usize>() {
                                slot.slot = n;
                            }
                        }
                        "module" => slot.module = unquote_toml_str(val),
                        "part_number" => slot.part_number = unquote_toml_str(val),
                        "role" => slot.role = unquote_toml_str(val),
                        "address_range" => slot.address_range = unquote_toml_str(val),
                        "description" => slot.description = unquote_toml_str(val),
                        _ => {}
                    }
                }
            }
            Section::None => {}
        }
    }

    for (i, s) in cfg.slots.iter_mut().enumerate() {
        s.slot = i;
    }
    cfg
}

pub fn serialize_machine_toml(cfg: &MachineConfig) -> String {
    let mut out = String::from(
        "# rust-plc Machine & Hardware Rack Specification (100% Plain Text / Git-Native)\n\n",
    );
    out.push_str("[plc]\n");
    out.push_str(&format!("name = \"{}\"\n", escape_toml_str(&cfg.plc.name)));
    out.push_str(&format!(
        "model = \"{}\"\n",
        escape_toml_str(&cfg.plc.model)
    ));
    out.push_str(&format!("scan_period_us = {}\n", cfg.plc.scan_period_us));
    out.push_str(&format!(
        "fieldbus = \"{}\"\n",
        escape_toml_str(&cfg.plc.fieldbus)
    ));
    out.push_str(&format!(
        "interface = \"{}\"\n",
        escape_toml_str(&cfg.plc.interface)
    ));
    out.push_str(&format!("dc_sync0 = {}\n", cfg.plc.dc_sync0));

    for (i, s) in cfg.slots.iter().enumerate() {
        out.push_str("\n[[rack.slots]]\n");
        out.push_str(&format!("slot = {i}\n"));
        out.push_str(&format!("module = \"{}\"\n", escape_toml_str(&s.module)));
        out.push_str(&format!(
            "part_number = \"{}\"\n",
            escape_toml_str(&s.part_number)
        ));
        out.push_str(&format!("role = \"{}\"\n", escape_toml_str(&s.role)));
        if !s.address_range.is_empty() {
            out.push_str(&format!(
                "address_range = \"{}\"\n",
                escape_toml_str(&s.address_range)
            ));
        }
        out.push_str(&format!(
            "description = \"{}\"\n",
            escape_toml_str(&s.description)
        ));
    }
    out
}

const HARDWARE_CATALOG_JSON: &str = concat!(
    "[",
    "{\"module\":\"EK1100\",\"part_number\":\"EtherCAT Coupler\",\"role\":\"Bus Coupler\",\"category\":\"Fieldbus\",\"default_addr\":\"E-Bus\",\"description\":\"100BASE-TX EtherCAT junction and E-bus power feed\"},",
    "{\"module\":\"EL1008\",\"part_number\":\"8x DI 24VDC\",\"role\":\"Digital Input\",\"category\":\"Digital I/O\",\"default_addr\":\"%IX1.0 .. %IX1.7\",\"description\":\"8-channel 24VDC digital input terminal (3 ms filter)\"},",
    "{\"module\":\"EL2008\",\"part_number\":\"8x DO 24VDC\",\"role\":\"Digital Output\",\"category\":\"Digital I/O\",\"default_addr\":\"%QX1.0 .. %QX1.7\",\"description\":\"8-channel 24VDC 0.5A digital output terminal\"},",
    "{\"module\":\"EL3004\",\"part_number\":\"4x AI +/-10V / RTD\",\"role\":\"Analog Input\",\"category\":\"Analog I/O\",\"default_addr\":\"%IW2 .. %IW5\",\"description\":\"4-channel 16-bit analog input terminal\"},",
    "{\"module\":\"EL4004\",\"part_number\":\"4x AO 0..10V\",\"role\":\"Analog Output\",\"category\":\"Analog I/O\",\"default_addr\":\"%QW2 .. %QW5\",\"description\":\"4-channel 12-bit analog output terminal\"},",
    "{\"module\":\"EL5101\",\"part_number\":\"Incremental Encoder / HSC\",\"role\":\"Encoder / Counter\",\"category\":\"Encoders & HSC\",\"default_addr\":\"Encoder0 (32-bit ABZ)\",\"description\":\"32-bit incremental ABZ encoder & high-speed counter with hardware latch\"},",
    "{\"module\":\"EL5001\",\"part_number\":\"SSI Absolute Encoder\",\"role\":\"Encoder / Counter\",\"category\":\"Encoders & HSC\",\"default_addr\":\"Encoder1 (SSI)\",\"description\":\"1-channel SSI absolute encoder interface terminal\"},",
    "{\"module\":\"EL1904\",\"part_number\":\"4x FSoE Safety DI\",\"role\":\"Safety Input\",\"category\":\"Safety (FSoE)\",\"default_addr\":\"%IX_SAFE0..3\",\"description\":\"TwinSAFE / FSoE fail-safe 4-channel digital input\"},",
    "{\"module\":\"CiA402-Axis\",\"part_number\":\"Servo Drive CSP\",\"role\":\"Motion Axis\",\"category\":\"Drives & Motion\",\"default_addr\":\"EtherCAT.Slave5\",\"description\":\"EtherCAT CiA 402 Cyclic Synchronous Position servo drive\"},",
    "{\"module\":\"ModbusTCP-IO\",\"part_number\":\"Modbus TCP Coupler\",\"role\":\"Remote I/O\",\"category\":\"Fieldbus\",\"default_addr\":\"192.168.1.50:502\",\"description\":\"Remote Modbus TCP I/O coupler (FC01-FC16)\"}",
    "]"
);

pub fn machine_config_to_json(cfg: &MachineConfig) -> String {
    let mut slots_json = String::new();
    for (i, s) in cfg.slots.iter().enumerate() {
        if i > 0 {
            slots_json.push(',');
        }
        slots_json.push_str(&format!(
            "{{\"slot\":{},\"module\":\"{}\",\"part_number\":\"{}\",\"role\":\"{}\",\"address_range\":\"{}\",\"description\":\"{}\"}}",
            i,
            escape_json(&s.module),
            escape_json(&s.part_number),
            escape_json(&s.role),
            escape_json(&s.address_range),
            escape_json(&s.description),
        ));
    }
    format!(
        "{{\"plc\":{{\"name\":\"{}\",\"model\":\"{}\",\"scan_period_us\":{},\"fieldbus\":\"{}\",\"interface\":\"{}\",\"dc_sync0\":{}}},\"slots\":[{}],\"catalog\":{}}}",
        escape_json(&cfg.plc.name),
        escape_json(&cfg.plc.model),
        cfg.plc.scan_period_us,
        escape_json(&cfg.plc.fieldbus),
        escape_json(&cfg.plc.interface),
        cfg.plc.dc_sync0,
        slots_json,
        HARDWARE_CATALOG_JSON
    )
}

pub fn load_machine_config() -> MachineConfig {
    let dir = resolve_project_dir();
    let raw = fs::read_to_string(dir.join("machine.toml")).unwrap_or_default();
    parse_machine_toml(&raw)
}

pub fn load_hardware_json() -> String {
    let cfg = load_machine_config();
    machine_config_to_json(&cfg)
}

/// Derives a typed `EtherCatConfig` from `project/machine.toml`.
///
/// Slot 0 is the IPC CPU / MainDevice; Slots 1..N map to 0-based EtherCAT
/// ring positions `0..(N-1)` in physical daisy-chain order.
pub fn build_ethercat_config(
    cfg: &MachineConfig,
    interface_override: Option<&str>,
    tx_rx_cpu_core: Option<usize>,
    max_wkc_errors: u32,
) -> EtherCatConfig {
    let interface = interface_override
        .unwrap_or(&cfg.plc.interface)
        .trim()
        .to_string();
    let cycle_period_ns = cfg.plc.scan_period_us.max(50) * 1_000;

    let mut io_slaves = Vec::new();
    let mut analog_slaves = Vec::new();
    let mut encoder_slaves = Vec::new();
    let mut drives = Vec::new();
    let mut next_di_byte = 0usize;
    let mut next_dq_byte = 0usize;
    let mut next_ai_ch = 0usize;
    let mut next_aq_ch = 0usize;
    let mut next_enc = 0usize;
    let mut next_axis = 0usize;

    for s in cfg.slots.iter().skip(1) {
        let pos = (s.slot.saturating_sub(1)) as u16;
        let mod_up = s.module.to_ascii_uppercase();
        let role_lo = s.role.to_ascii_lowercase();

        if mod_up.starts_with("CIA402") || role_lo.contains("axis") || role_lo.contains("motion") {
            drives.push(DriveSlaveMapping {
                position: pos,
                axis_index: next_axis,
                use_dc_sync0: cfg.plc.dc_sync0,
                sync0_period_ns: cycle_period_ns,
                configure_standard_pdos: true,
                vendor_id: None,
                product_code: None,
            });
            next_axis += 1;
        } else if mod_up.starts_with("EL5")
            || role_lo.contains("encoder")
            || role_lo.contains("counter")
        {
            let format = if mod_up.starts_with("EL50") {
                EncoderFormat::BeckhoffEl5001
            } else {
                EncoderFormat::BeckhoffEl5101
            };
            encoder_slaves.push(EncoderSlaveMapping {
                position: pos,
                encoder_index: next_enc,
                format,
            });
            next_enc += 1;
        } else if mod_up.contains("EL3") || mod_up.contains("EL4") || role_lo.contains("analog") {
            let has_ai = mod_up.contains("EL3")
                || role_lo.contains("analog input")
                || role_lo.contains("analog process");
            let has_aq = mod_up.contains("EL4")
                || role_lo.contains("analog output")
                || role_lo.contains("analog process");
            let ai_ch = if has_ai { 4 } else { 0 };
            let aq_ch = if has_aq { 4 } else { 0 };
            analog_slaves.push(AnalogSlaveMapping {
                position: pos,
                ai_offset: next_ai_ch,
                ai_channels: ai_ch,
                ai_format: AnalogChannelFormat::StatusAndI16,
                aq_offset: next_aq_ch,
                aq_channels: aq_ch,
                aq_format: AnalogChannelFormat::CompactI16,
            });
            next_ai_ch += ai_ch;
            next_aq_ch += aq_ch;
        } else if mod_up.starts_with("EL1") || role_lo.contains("digital input") {
            let len = if mod_up.starts_with("EL18") { 2 } else { 1 };
            io_slaves.push(IoSlaveMapping {
                position: pos,
                vendor_id: None,
                product_code: None,
                di_offset: next_di_byte,
                di_len: len,
                dq_offset: 0,
                dq_len: 0,
            });
            next_di_byte += len;
        } else if mod_up.starts_with("EL2") || role_lo.contains("digital output") {
            let len = if mod_up.starts_with("EL28") { 2 } else { 1 };
            io_slaves.push(IoSlaveMapping {
                position: pos,
                vendor_id: None,
                product_code: None,
                di_offset: 0,
                di_len: 0,
                dq_offset: next_dq_byte,
                dq_len: len,
            });
            next_dq_byte += len;
        }
    }

    EtherCatConfig {
        interface,
        tx_rx_cpu_core,
        cycle_period_ns,
        max_wkc_errors: max_wkc_errors.max(1),
        io_slaves,
        analog_slaves,
        encoder_slaves,
        drives,
    }
}

/// Derives a typed `ModbusTcpConfig` from `project/machine.toml` (or an explicit `--modbus-addr`).
pub fn build_modbus_config(
    cfg: &MachineConfig,
    addr_override: Option<&str>,
    max_comm_errors: u32,
) -> Result<ModbusTcpConfig, String> {
    let raw_addr = if let Some(ov) = addr_override {
        ov.trim().to_string()
    } else {
        cfg.slots
            .iter()
            .find(|s| {
                s.module.to_ascii_lowercase().contains("modbus")
                    || s.role.to_ascii_lowercase().contains("remote i/o")
            })
            .map(|s| s.address_range.trim().to_string())
            .filter(|a| !a.is_empty())
            .unwrap_or_else(|| "127.0.0.1:502".to_string())
    };

    let remote_addr: SocketAddr = raw_addr
        .parse()
        .map_err(|_| format!("invalid Modbus TCP address '{raw_addr}' (expected IP:PORT)"))?;

    Ok(ModbusTcpConfig {
        remote_addr,
        unit_id: 1,
        socket_timeout: Duration::from_millis(50),
        poll_interval: Duration::from_millis(5),
        di_start_addr: 0,
        di_bit_count: 8,
        dq_start_addr: 0,
        dq_bit_count: 8,
        ai_start_addr: 0,
        ai_reg_count: 1,
        aq_start_addr: 0,
        aq_reg_count: 1,
        max_comm_errors: max_comm_errors.max(1),
    })
}

pub fn save_hardware_from_json(parsed: &JsonValue) -> Result<(String, String), String> {
    let plc_obj = parsed
        .get("plc")
        .ok_or_else(|| "missing 'plc' object".to_string())?;
    let name = plc_obj
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Packaging_Cell_1")
        .trim()
        .to_string();
    if name.is_empty() {
        return Err("PLC name cannot be empty".into());
    }
    let scan_period_us = plc_obj
        .get("scan_period_us")
        .and_then(|v| v.as_u64())
        .unwrap_or(1000);
    if !(250..=100_000).contains(&scan_period_us) {
        return Err("scan_period_us must be between 250 and 100000 us".into());
    }
    let plc = PlcConfig {
        name,
        model: plc_obj
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or("Linux PREEMPT_RT Soft-PLC (x86_64)")
            .trim()
            .to_string(),
        scan_period_us,
        fieldbus: plc_obj
            .get("fieldbus")
            .and_then(|v| v.as_str())
            .unwrap_or("ethercat")
            .trim()
            .to_string(),
        interface: plc_obj
            .get("interface")
            .and_then(|v| v.as_str())
            .unwrap_or("enp2s0")
            .trim()
            .to_string(),
        dc_sync0: matches!(plc_obj.get("dc_sync0"), Some(JsonValue::Bool(true))),
    };

    let Some(JsonValue::Array(slot_items)) = parsed.get("slots") else {
        return Err("missing 'slots' array".into());
    };
    if slot_items.is_empty() {
        return Err("hardware rack must contain at least Slot 0 (CPU)".into());
    }
    if slot_items.len() > 32 {
        return Err("hardware rack cannot exceed 32 slots".into());
    }

    let mut slots = Vec::with_capacity(slot_items.len());
    for (idx, item) in slot_items.iter().enumerate() {
        let module = item
            .get("module")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if module.is_empty() {
            return Err(format!("slot {idx} module name cannot be empty"));
        }
        slots.push(RackSlotConfig {
            slot: idx,
            module,
            part_number: item
                .get("part_number")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string(),
            role: item
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string(),
            address_range: item
                .get("address_range")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string(),
            description: item
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string(),
        });
    }

    let cfg = MachineConfig { plc, slots };
    let toml = serialize_machine_toml(&cfg);
    save_project_file("machine.toml", &toml)?;
    let msg = format!(
        "Downloaded hardware config to project/machine.toml ({} slots, {} @ {} us)",
        cfg.slots.len(),
        cfg.plc.fieldbus,
        cfg.plc.scan_period_us
    );
    Ok((msg, machine_config_to_json(&cfg)))
}

pub fn resolve_project_dir() -> PathBuf {
    if let Some(lock) = OVERRIDE_PROJECT_DIR.get() {
        if let Some(p) = lock.lock().unwrap_or_else(|e| e.into_inner()).clone() {
            return p;
        }
    }
    if let Ok(env_dir) = std::env::var("PLC_PROJECT_DIR") {
        let p = PathBuf::from(env_dir);
        if p.is_dir() {
            return p;
        }
    }
    let cwd_proj = PathBuf::from("project");
    if cwd_proj.is_dir() {
        return cwd_proj;
    }
    let cwd_example = PathBuf::from("examples/packaging-cell");
    if cwd_example.is_dir() {
        return cwd_example;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/packaging-cell")
}

pub fn read_project_file(name: &str) -> Result<String, String> {
    if !ALLOWED_FILES.contains(&name) {
        return Err(format!("file '{name}' is not in allowlist"));
    }
    let dir = resolve_project_dir();
    fs::read_to_string(dir.join(name)).map_err(|e| format!("cannot read project/{name}: {e}"))
}

pub fn list_and_read_files_json() -> String {
    let dir = resolve_project_dir();
    let mut items = String::new();
    for (i, &name) in ALLOWED_FILES.iter().enumerate() {
        if i > 0 {
            items.push(',');
        }
        let path = dir.join(name);
        let content = fs::read_to_string(&path).unwrap_or_default();
        items.push_str(&format!(
            "{{\"name\":\"{}\",\"exists\":{},\"content\":\"{}\"}}",
            escape_json(name),
            path.exists(),
            escape_json(&content)
        ));
    }
    format!(
        "{{\"dir\":\"{}\",\"files\":[{}]}}",
        escape_json(&dir.display().to_string()),
        items
    )
}

pub fn save_project_file(name: &str, content: &str) -> Result<String, String> {
    if !ALLOWED_FILES.contains(&name) {
        return Err(format!(
            "file '{name}' is not in allowlist ({})",
            ALLOWED_FILES.join(", ")
        ));
    }
    if content.len() > 128 * 1024 {
        return Err("file content exceeds 128 KiB limit".into());
    }
    let dir = resolve_project_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create project dir: {e}"))?;
    let target = dir.join(name);
    let tmp = dir.join(format!("{name}.tmp"));
    fs::write(&tmp, content).map_err(|e| format!("write failed: {e}"))?;
    fs::rename(&tmp, &target).map_err(|e| format!("atomic rename failed: {e}"))?;
    Ok(format!("Saved project/{name} ({} bytes)", content.len()))
}

pub fn append_tag_to_toml(
    name: &str,
    address: &str,
    data_type: &str,
    safety: bool,
    comment: &str,
) -> Result<String, String> {
    if name.trim().is_empty() || address.trim().is_empty() {
        return Err("tag name and address are required".into());
    }
    let dir = resolve_project_dir();
    let path = dir.join("tags.toml");
    let mut existing = fs::read_to_string(&path).unwrap_or_default();
    if !existing.ends_with('\n') && !existing.is_empty() {
        existing.push('\n');
    }
    let block = format!(
        "\n[[tags]]\nname = \"{}\"\naddress = \"{}\"\ntype = \"{}\"\nsafety = {}\ncomment = \"{}\"\n",
        name.replace('"', "'"),
        address.replace('"', "'"),
        data_type.replace('"', "'"),
        safety,
        comment.replace('"', "'"),
    );
    existing.push_str(&block);
    save_project_file("tags.toml", &existing)?;
    Ok(format!(
        "Added tag '{name}' ({address}) to project/tags.toml"
    ))
}

pub fn validate_all_project_files() -> Result<String, String> {
    let dir = resolve_project_dir();
    let mut file_count = 0usize;
    for &name in &["machine.toml", "tags.toml"] {
        let p = dir.join(name);
        if !p.exists() {
            return Err(format!("missing {}/{name}", dir.display()));
        }
        let _ = fs::read_to_string(&p).map_err(|e| format!("cannot read {name}: {e}"))?;
        file_count += 1;
    }
    for &opt in &[
        "main.st",
        "program.toml",
        "watch_table.toml",
        "preferences.json",
    ] {
        let p = dir.join(opt);
        if p.exists() {
            let content = fs::read_to_string(&p).map_err(|e| format!("cannot read {opt}: {e}"))?;
            if opt.ends_with(".json") {
                let _ = crate::json::parse_json(&content)
                    .map_err(|e| format!("invalid JSON in {}/{opt}: {e}", dir.display()))?;
            }
            file_count += 1;
        }
    }
    let tags_raw = fs::read_to_string(dir.join("tags.toml")).unwrap_or_default();
    let tag_count = tags_raw.matches("[[tags]]").count();
    Ok(format!(
        "Validated {file_count} project files in {} ({tag_count} tags)",
        dir.display()
    ))
}

#[allow(dead_code)]
fn _ensure_path_helper(_p: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn machine_toml_round_trip_preserves_plc_and_slots() {
        let sample = r#"
[plc]
name = "Line_A_PLC"
model = "Linux PREEMPT_RT"
scan_period_us = 500
fieldbus = "ethercat"
interface = "eth0"
dc_sync0 = true

[[rack.slots]]
slot = 0
module = "IPC-CPU"
part_number = "Linux-RT-x64"
role = "CPU"
description = "Main controller"

[[rack.slots]]
slot = 1
module = "EL1008"
part_number = "8x DI 24VDC"
role = "Digital Input"
address_range = "%IX0.0 .. %IX0.7"
description = "Safety and sensors"
"#;
        let parsed = parse_machine_toml(sample);
        assert_eq!(parsed.plc.name, "Line_A_PLC");
        assert_eq!(parsed.plc.scan_period_us, 500);
        assert!(parsed.plc.dc_sync0);
        assert_eq!(parsed.slots.len(), 2);
        assert_eq!(parsed.slots[1].address_range, "%IX0.0 .. %IX0.7");

        let serialized = serialize_machine_toml(&parsed);
        let reparsed = parse_machine_toml(&serialized);
        assert_eq!(parsed, reparsed);
    }
}
