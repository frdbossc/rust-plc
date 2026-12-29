//! Hardware-to-program checks (`machine.toml`, `tags.toml`, and Structured Text):
//! - Addresses without matching hardware in the rack (`E0001`).
//! - Installed I/O or encoder slots that are completely unused (`W0003`).
//! - Duplicate writes to the same output address across POUs, via alias + direct address,
//!   or via two overlapping `AT %Q...` aliases (`E0001`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::ops::Range;

use plc_lang::ast::{
    Call, Declaration, Expr, Node, Part, Pou, PouKind, SectionKind, Step, Stmt, TypeExpr,
};
use plc_lang::literal::{Address as LangAddress, AddressSize};
use plc_lang::{parse, FileId, LineIndex, Parsed, SourceFile};
use plc_project::rack::{self, Module};
use plc_project::{Address as ProjectAddress, Project};
use plc_vm::memory::{Area, DATA_START, INPUT_BYTES, OUTPUTS_START, OUTPUT_BYTES};
use plc_vm::{Artifact, MemType, Op};
use serde::Deserialize;
use toml::Spanned;

use crate::diagnostic::{Diagnostic, Severity, PROJECT_FILE, UNUSED_HARDWARE};

/// Diagnostics produced by hardware and duplicate-output checks.
pub struct Report {
    pub errors: Vec<Diagnostic>,
    pub warnings: Vec<Diagnostic>,
}

struct ParsedFile<'a> {
    source: &'a SourceFile,
    lines: LineIndex,
    parsed: Parsed,
}

pub fn check(project: &Project, files: &[SourceFile], artifact: &Artifact) -> Report {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    let parsed_files: Vec<ParsedFile<'_>> = files
        .iter()
        .enumerate()
        .map(|(index, source)| {
            let text = std::str::from_utf8(&source.text).unwrap_or("");
            ParsedFile {
                source,
                lines: LineIndex::new(&source.text),
                parsed: parse(FileId(index as u16), text),
            }
        })
        .collect();

    check_duplicate_outputs(&parsed_files, &mut errors);
    check_rack_hardware(project, &parsed_files, artifact, &mut errors, &mut warnings);

    Report { errors, warnings }
}

// ---------------------------------------------------------------------------
// Rack hardware checks (missing hardware = E0001, unused hardware = W0003)
// ---------------------------------------------------------------------------

enum SliceKind {
    Io {
        di: Range<usize>,
        dq: Range<usize>,
        ai: Range<usize>,
        aq: Range<usize>,
    },
    Encoder(usize),
}

struct SlotSlice {
    slot: u32,
    module: String,
    kind: SliceKind,
}

impl SlotSlice {
    fn is_used(
        &self,
        used_inputs: &[bool; INPUT_BYTES],
        used_outputs: &[bool; OUTPUT_BYTES],
    ) -> bool {
        match &self.kind {
            SliceKind::Io { di, dq, ai, aq } => {
                di.clone().any(|b| used_inputs[b])
                    || dq.clone().any(|b| used_outputs[b])
                    || ai
                        .clone()
                        .any(|ch| used_inputs[64 + 2 * ch] || used_inputs[64 + 2 * ch + 1])
                    || aq
                        .clone()
                        .any(|ch| used_outputs[64 + 2 * ch] || used_outputs[64 + 2 * ch + 1])
            }
            SliceKind::Encoder(enc) => (0..4).any(|off| used_inputs[80 + 4 * enc + off]),
        }
    }

    fn range_label(&self) -> String {
        match &self.kind {
            SliceKind::Io { di, dq, ai, aq } => {
                let mut parts = Vec::new();
                if !di.is_empty() {
                    parts.push(format!("%IX{}.0..%IX{}.7", di.start, di.end - 1));
                }
                if !dq.is_empty() {
                    parts.push(format!("%QX{}.0..%QX{}.7", dq.start, dq.end - 1));
                }
                if !ai.is_empty() {
                    let first = 64 + 2 * ai.start;
                    let last = 64 + 2 * (ai.end - 1);
                    if first == last {
                        parts.push(format!("%IW{first}"));
                    } else {
                        parts.push(format!("%IW{first}..%IW{last}"));
                    }
                }
                if !aq.is_empty() {
                    let first = 64 + 2 * aq.start;
                    let last = 64 + 2 * (aq.end - 1);
                    if first == last {
                        parts.push(format!("%QW{first}"));
                    } else {
                        parts.push(format!("%QW{first}..%QW{last}"));
                    }
                }
                parts.join(", ")
            }
            SliceKind::Encoder(enc) => format!("%ID{}", 80 + 4 * enc),
        }
    }
}

struct RackLayout {
    di_bytes: usize,
    dq_bytes: usize,
    ai_channels: usize,
    aq_channels: usize,
    encoders: usize,
    slices: Vec<SlotSlice>,
}

impl RackLayout {
    fn from_devices(devices: &[rack::Device]) -> Self {
        let mut layout = RackLayout {
            di_bytes: 0,
            dq_bytes: 0,
            ai_channels: 0,
            aq_channels: 0,
            encoders: 0,
            slices: Vec::new(),
        };
        for device in devices {
            match device.module {
                Module::Coupler | Module::Drive | Module::Modbus(_) => {}
                Module::Io(size) => {
                    let di = layout.di_bytes..layout.di_bytes + size.di;
                    let dq = layout.dq_bytes..layout.dq_bytes + size.dq;
                    let ai = layout.ai_channels..layout.ai_channels + size.ai;
                    let aq = layout.aq_channels..layout.aq_channels + size.aq;
                    layout.di_bytes += size.di;
                    layout.dq_bytes += size.dq;
                    layout.ai_channels += size.ai;
                    layout.aq_channels += size.aq;
                    layout.slices.push(SlotSlice {
                        slot: device.slot,
                        module: device.name.clone(),
                        kind: SliceKind::Io { di, dq, ai, aq },
                    });
                }
                Module::Encoder(_) => {
                    let enc = layout.encoders;
                    layout.encoders += 1;
                    layout.slices.push(SlotSlice {
                        slot: device.slot,
                        module: device.name.clone(),
                        kind: SliceKind::Encoder(enc),
                    });
                }
            }
        }
        layout
    }

    fn has_input_byte(&self, byte: usize) -> bool {
        if byte < 8 {
            byte < self.di_bytes
        } else if (64..80).contains(&byte) {
            (byte - 64) / 2 < self.ai_channels
        } else if (80..96).contains(&byte) {
            (byte - 80) / 4 < self.encoders
        } else {
            false
        }
    }

    fn has_output_byte(&self, byte: usize) -> bool {
        if byte < 8 {
            byte < self.dq_bytes
        } else if (64..80).contains(&byte) {
            (byte - 64) / 2 < self.aq_channels
        } else {
            false
        }
    }

    fn has_span(&self, is_input: bool, start_byte: usize, len: usize) -> bool {
        len > 0
            && (start_byte..start_byte + len).all(|b| {
                if is_input {
                    self.has_input_byte(b)
                } else {
                    self.has_output_byte(b)
                }
            })
    }

    fn missing_reason(&self, is_input: bool, byte: usize) -> String {
        if is_input {
            if byte < 8 {
                if self.di_bytes == 0 {
                    "rack has no digital input module".to_string()
                } else {
                    format!(
                        "rack has {} digital input byte(s): %IX0.0..%IX{}.7",
                        self.di_bytes,
                        self.di_bytes - 1
                    )
                }
            } else if (64..80).contains(&byte) {
                if self.ai_channels == 0 {
                    "rack has no analog input module".to_string()
                } else {
                    format!(
                        "rack has {} analog input channel(s): %IW64..%IW{}",
                        self.ai_channels,
                        64 + 2 * (self.ai_channels - 1)
                    )
                }
            } else if self.encoders == 0 {
                "rack has no encoder module".to_string()
            } else {
                format!(
                    "rack has {} encoder channel(s): %ID80..%ID{}",
                    self.encoders,
                    80 + 4 * (self.encoders - 1)
                )
            }
        } else if byte < 8 {
            if self.dq_bytes == 0 {
                "rack has no digital output module".to_string()
            } else {
                format!(
                    "rack has {} digital output byte(s): %QX0.0..%QX{}.7",
                    self.dq_bytes,
                    self.dq_bytes - 1
                )
            }
        } else if self.aq_channels == 0 {
            "rack has no analog output module".to_string()
        } else {
            format!(
                "rack has {} analog output channel(s): %QW64..%QW{}",
                self.aq_channels,
                64 + 2 * (self.aq_channels - 1)
            )
        }
    }
}

fn check_rack_hardware(
    project: &Project,
    parsed_files: &[ParsedFile<'_>],
    artifact: &Artifact,
    errors: &mut Vec<Diagnostic>,
    warnings: &mut Vec<Diagnostic>,
) {
    if project.config.slots.is_empty() {
        return;
    }
    let Ok(devices) = rack::check(&project.config.slots, Some(&project.config.plc.fieldbus)) else {
        return;
    };
    if devices
        .iter()
        .any(|d| matches!(d.module, Module::Modbus(_)))
    {
        return;
    }

    let layout = RackLayout::from_devices(&devices);
    let mut used_inputs = [false; INPUT_BYTES];
    let mut used_outputs = [false; OUTPUT_BYTES];
    let mut reported_st_missing: HashSet<(bool, usize, Option<u8>, usize)> = HashSet::new();
    let mut reported_output_bytes: HashSet<usize> = HashSet::new();

    // 1. Inspect compiled bytecode for all memory accesses below DATA_START.
    let code = &artifact.program.code;
    for (pc, op) in code.iter().enumerate() {
        let access = match *op {
            Op::Load { ty, at } if at < DATA_START => {
                let bit = if ty == MemType::U8 && is_digital_mem_addr(at) {
                    match code.get(pc + 1) {
                        Some(Op::BitGet { bit } | Op::BitSet { bit }) if *bit < 8 => Some(*bit),
                        _ => None,
                    }
                } else {
                    None
                };
                Some((at, ty.size() as usize, bit))
            }
            Op::Store { ty, at } if at < DATA_START => {
                let bit = if ty == MemType::U8 && is_digital_mem_addr(at) {
                    match pc.checked_sub(1).and_then(|p| code.get(p)) {
                        Some(Op::BitSet { bit }) if *bit < 8 => Some(*bit),
                        _ => None,
                    }
                } else {
                    None
                };
                Some((at, ty.size() as usize, bit))
            }
            Op::Addr { at } if at < DATA_START => {
                let len = match code.get(pc + 1) {
                    Some(Op::RefSet { slot }) => artifact
                        .program
                        .refs
                        .get(usize::from(*slot))
                        .copied()
                        .unwrap_or(1) as usize,
                    Some(Op::LoadAt { ty } | Op::StoreAt { ty }) => ty.size() as usize,
                    _ => 1,
                };
                Some((at, len, None))
            }
            _ => None,
        };

        let Some((mem_at, len, bit)) = access else {
            continue;
        };
        let Some((is_input, byte)) = mem_to_io(mem_at) else {
            continue;
        };
        mark_used(is_input, byte, len, &mut used_inputs, &mut used_outputs);
        if !layout.has_span(is_input, byte, len) {
            let key = (is_input, byte, bit, len);
            if reported_st_missing.insert(key) {
                if !is_input {
                    for b in byte..byte + len {
                        reported_output_bytes.insert(b);
                    }
                }
                let addr_text = format_io_access(is_input, byte, bit, len);
                let first_missing = (byte..byte + len)
                    .find(|&b| {
                        if is_input {
                            !layout.has_input_byte(b)
                        } else {
                            !layout.has_output_byte(b)
                        }
                    })
                    .unwrap_or(byte);
                let reason = layout.missing_reason(is_input, first_missing);
                let (file, line) = match artifact.lines.find(pc as u32) {
                    Some((f, l)) => (f.to_string(), Some(l as usize)),
                    None => ("src".to_string(), None),
                };
                errors.push(Diagnostic {
                    severity: Severity::Error,
                    file,
                    line,
                    column: None,
                    code: PROJECT_FILE,
                    message: format!("address {addr_text} has no hardware in machine.toml ({reason})"),
                    help: Some(
                        "add a matching module under [[rack.slots]] in machine.toml, or change the address"
                            .to_string(),
                    ),
                });
            }
        }
    }

    // 2. Also inspect `artifact.program.written` for output bytes.
    for (byte, &mask) in artifact.program.written.iter().enumerate() {
        if mask == 0 {
            continue;
        }
        used_outputs[byte] = true;
        if !layout.has_output_byte(byte) && !reported_output_bytes.contains(&byte) {
            reported_output_bytes.insert(byte);
            let addr_text = if byte < 8 {
                format!("%QX{byte}.{}", mask.trailing_zeros())
            } else {
                format!("%QW{}", byte & !1)
            };
            let reason = layout.missing_reason(false, byte);
            errors.push(Diagnostic {
                severity: Severity::Error,
                file: "src".to_string(),
                line: None,
                column: None,
                code: PROJECT_FILE,
                message: format!("address {addr_text} has no hardware in machine.toml ({reason})"),
                help: Some(
                    "add a matching module under [[rack.slots]] in machine.toml, or change the address"
                        .to_string(),
                ),
            });
        }
    }

    // 3. Check `AT` declarations in ST source (catches missing hardware even on unread bindings).
    for pf in parsed_files {
        let check_decls =
            |decls: &[Declaration],
             errors: &mut Vec<Diagnostic>,
             reported: &mut HashSet<(bool, usize, Option<u8>, usize)>| {
                for decl in decls {
                    let Some(Node {
                        value: Ok(addr),
                        span,
                    }) = &decl.at
                    else {
                        continue;
                    };
                    let is_input = addr.area == Area::Input;
                    let byte = addr.byte as usize;
                    let len = addr.size.bytes() as usize;
                    let bit = (addr.size == AddressSize::Bit).then_some(addr.bit);
                    if !layout.has_span(is_input, byte, len)
                        && reported.insert((is_input, byte, bit, len))
                    {
                        let (line, column) = pf.lines.position(&pf.source.text, span.start);
                        let addr_text = format_lang_address(*addr);
                        let first_missing = (byte..byte + len)
                            .find(|&b| {
                                if is_input {
                                    !layout.has_input_byte(b)
                                } else {
                                    !layout.has_output_byte(b)
                                }
                            })
                            .unwrap_or(byte);
                        let reason = layout.missing_reason(is_input, first_missing);
                        errors.push(Diagnostic {
                        severity: Severity::Error,
                        file: pf.source.path.clone(),
                        line: Some(line as usize),
                        column: Some(column),
                        code: PROJECT_FILE,
                        message: format!(
                            "address {addr_text} has no hardware in machine.toml ({reason})"
                        ),
                        help: Some(
                            "add a matching module under [[rack.slots]] in machine.toml, or change the address"
                                .to_string(),
                        ),
                    });
                    }
                }
            };
        for part in &pf.parsed.parts {
            match part {
                Part::Section(section) => {
                    check_decls(&section.declarations, errors, &mut reported_st_missing);
                }
                Part::Pou(pou) => {
                    for section in &pou.sections {
                        check_decls(&section.declarations, errors, &mut reported_st_missing);
                    }
                }
                Part::Types(_) => {}
            }
        }
    }

    // 4. Inspect `tags.toml` addresses.
    let tag_lines = read_tag_lines(project);
    for (index, tag) in project.tags.iter().enumerate() {
        let Ok(addr) = tag.address.parse::<ProjectAddress>() else {
            continue;
        };
        let is_input = addr.is_input();
        let byte = usize::from(addr.byte());
        let len = usize::from(addr.size());
        mark_used(is_input, byte, len, &mut used_inputs, &mut used_outputs);
        if !layout.has_span(is_input, byte, len) {
            let reason = layout.missing_reason(is_input, byte);
            errors.push(Diagnostic {
                severity: Severity::Error,
                file: "tags.toml".to_string(),
                line: tag_lines.get(index).copied(),
                column: None,
                code: PROJECT_FILE,
                message: format!(
                    "tag {:?}: address {addr} has no hardware in machine.toml ({reason})",
                    tag.name
                ),
                help: Some(
                    "add a matching module under [[rack.slots]] in machine.toml, or update the tag address"
                        .to_string(),
                ),
            });
        }
    }

    // 5. Inspect `[safe_outputs]` in `machine.toml`.
    let machine_lines = read_machine_lines(project);
    for safe in &project.config.safe_outputs {
        let addr = safe.address;
        let byte = usize::from(addr.byte());
        let len = usize::from(addr.size());
        mark_used(false, byte, len, &mut used_inputs, &mut used_outputs);
        if !layout.has_span(false, byte, len) {
            let reason = layout.missing_reason(false, byte);
            errors.push(Diagnostic {
                severity: Severity::Error,
                file: "machine.toml".to_string(),
                line: machine_lines.safe_outputs.get(&addr).copied(),
                column: None,
                code: PROJECT_FILE,
                message: format!(
                    "safe_outputs: address {addr} has no hardware in machine.toml ({reason})"
                ),
                help: Some(
                    "add a matching output module under [[rack.slots]] in machine.toml, or remove this safe_outputs entry"
                        .to_string(),
                ),
            });
        }
    }

    // 6. Warn on installed I/O or encoder slots that are completely unused.
    for slice in &layout.slices {
        if !slice.is_used(&used_inputs, &used_outputs) {
            warnings.push(Diagnostic {
                severity: Severity::Warning,
                file: "machine.toml".to_string(),
                line: machine_lines.slots.get(&slice.slot).copied(),
                column: None,
                code: UNUSED_HARDWARE,
                message: format!(
                    "slot {}: {} ({}) is not used by the program, tags, or safe_outputs",
                    slice.slot,
                    slice.module,
                    slice.range_label()
                ),
                help: Some(
                    "reference an address on this module, or remove the slot from machine.toml if it is not fitted"
                        .to_string(),
                ),
            });
        }
    }
}

fn is_digital_mem_addr(at: u32) -> bool {
    at < 8 || (OUTPUTS_START..OUTPUTS_START + 8).contains(&at)
}

fn mem_to_io(at: u32) -> Option<(bool, usize)> {
    if (at as usize) < INPUT_BYTES {
        Some((true, at as usize))
    } else if at >= OUTPUTS_START && ((at - OUTPUTS_START) as usize) < OUTPUT_BYTES {
        Some((false, (at - OUTPUTS_START) as usize))
    } else {
        None
    }
}

fn mark_used(
    is_input: bool,
    start_byte: usize,
    len: usize,
    used_inputs: &mut [bool; INPUT_BYTES],
    used_outputs: &mut [bool; OUTPUT_BYTES],
) {
    let target = if is_input {
        used_inputs.as_mut_slice()
    } else {
        used_outputs.as_mut_slice()
    };
    for byte in start_byte..start_byte + len {
        if let Some(slot) = target.get_mut(byte) {
            *slot = true;
        }
    }
}

fn format_io_access(is_input: bool, byte: usize, bit: Option<u8>, len: usize) -> String {
    let area = if is_input { 'I' } else { 'Q' };
    if let Some(bit) = bit {
        return format!("%{area}X{byte}.{bit}");
    }
    match len {
        1 => format!("%{area}B{byte}"),
        2 => format!("%{area}W{byte}"),
        4 => format!("%{area}D{byte}"),
        _ => format!("%{area}B{byte}"),
    }
}

fn format_lang_address(addr: LangAddress) -> String {
    let area = match addr.area {
        Area::Input => 'I',
        Area::Output => 'Q',
    };
    match addr.size {
        AddressSize::Bit => format!("%{area}X{}.{}", addr.byte, addr.bit),
        AddressSize::Byte => format!("%{area}B{}", addr.byte),
        AddressSize::Word => format!("%{area}W{}", addr.byte),
        AddressSize::Double => format!("%{area}D{}", addr.byte),
    }
}

// ---------------------------------------------------------------------------
// Duplicate output write checks (E0001)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct AtBinding {
    display_name: String,
    addr: LangAddress,
}

#[derive(Clone, Debug, Default)]
struct PouInOutInfo {
    inout_names: HashSet<String>,
    /// For `FUNCTION`s: whether each positional parameter (`VAR_INPUT` / `VAR_IN_OUT`) is `VAR_IN_OUT`.
    positional_inouts: Vec<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum WriteVia {
    Direct(String),
    Var(String),
}

struct OutputWrite {
    pou_name: String,
    pou_key: String,
    via: WriteVia,
    via_display: String,
    file: String,
    line: usize,
    column: u32,
    bytes: Vec<(u8, u8)>,
}

fn check_duplicate_outputs(parsed_files: &[ParsedFile<'_>], errors: &mut Vec<Diagnostic>) {
    // Pass 1: Collect global AT %Q bindings, global variable types, and POU VAR_IN_OUT signatures.
    let mut global_at: HashMap<String, AtBinding> = HashMap::new();
    let mut global_var_types: HashMap<String, String> = HashMap::new();
    let mut pou_inouts: HashMap<String, PouInOutInfo> = HashMap::new();

    for pf in parsed_files {
        for part in &pf.parsed.parts {
            match part {
                Part::Section(section) if section.kind == SectionKind::Global => {
                    collect_at_and_types(
                        &section.declarations,
                        &mut global_at,
                        &mut global_var_types,
                    );
                }
                Part::Pou(pou) => {
                    let mut info = PouInOutInfo::default();
                    for section in &pou.sections {
                        match section.kind {
                            SectionKind::InOut => {
                                for decl in &section.declarations {
                                    for name in &decl.names {
                                        info.inout_names.insert(name.text.to_ascii_lowercase());
                                        if pou.kind == PouKind::Function {
                                            info.positional_inouts.push(true);
                                        }
                                    }
                                }
                            }
                            SectionKind::Input if pou.kind == PouKind::Function => {
                                for decl in &section.declarations {
                                    for _ in &decl.names {
                                        info.positional_inouts.push(false);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    pou_inouts.insert(pou.name.text.to_ascii_lowercase(), info);
                }
                Part::Section(_) | Part::Types(_) => {}
            }
        }
    }

    // Pass 2: Walk every POU body and collect all writes to `%Q` outputs.
    let mut writes: Vec<OutputWrite> = Vec::new();
    for pf in parsed_files {
        for part in &pf.parsed.parts {
            let Part::Pou(pou) = part else {
                continue;
            };
            collect_pou_writes(
                pf,
                pou,
                &global_at,
                &global_var_types,
                &pou_inouts,
                &mut writes,
            );
        }
    }

    // Pass 3: Detect conflicts per output bit.
    let mut first_writer: [[Option<usize>; 8]; OUTPUT_BYTES] = [[None; 8]; OUTPUT_BYTES];
    let mut reported_pairs: HashSet<(String, WriteVia, String, WriteVia)> = HashSet::new();

    for (idx, current) in writes.iter().enumerate() {
        for &(byte, mask) in &current.bytes {
            let b = usize::from(byte);
            if b >= OUTPUT_BYTES {
                continue;
            }
            for bit in 0u8..8 {
                if mask & (1u8 << bit) == 0 {
                    continue;
                }
                match first_writer[b][usize::from(bit)] {
                    None => first_writer[b][usize::from(bit)] = Some(idx),
                    Some(prev_idx) => {
                        let prev = &writes[prev_idx];
                        if prev.pou_key == current.pou_key && prev.via == current.via {
                            continue;
                        }
                        let pair = (
                            prev.pou_key.clone(),
                            prev.via.clone(),
                            current.pou_key.clone(),
                            current.via.clone(),
                        );
                        if !reported_pairs.insert(pair) {
                            continue;
                        }
                        let overlap_addr = format_overlap_address(prev, current, byte, bit);
                        let message = if prev.pou_key != current.pou_key {
                            format!(
                                "output {overlap_addr} is written in both {} and {} (first written at {}:{})",
                                prev.pou_name, current.pou_name, prev.file, prev.line
                            )
                        } else {
                            format!(
                                "output {overlap_addr} is written through both {} and {} (first written at {}:{})",
                                prev.via_display, current.via_display, prev.file, prev.line
                            )
                        };
                        errors.push(Diagnostic {
                            severity: Severity::Error,
                            file: current.file.clone(),
                            line: Some(current.line),
                            column: Some(current.column),
                            code: PROJECT_FILE,
                            message,
                            help: Some(
                                "write each output from a single POU using one variable or address"
                                    .to_string(),
                            ),
                        });
                    }
                }
            }
        }
    }
}

fn collect_at_and_types(
    declarations: &[Declaration],
    at_map: &mut HashMap<String, AtBinding>,
    var_types: &mut HashMap<String, String>,
) {
    for decl in declarations {
        let type_name = extract_named_type(&decl.ty.value);
        for name in &decl.names {
            let key = name.text.to_ascii_lowercase();
            if let Some(ty_name) = &type_name {
                var_types.insert(key.clone(), ty_name.clone());
            }
            if let Some(Node {
                value: Ok(addr), ..
            }) = &decl.at
            {
                if addr.area == Area::Output {
                    at_map.insert(
                        key,
                        AtBinding {
                            display_name: name.text.to_string(),
                            addr: *addr,
                        },
                    );
                }
            }
        }
    }
}

fn extract_named_type(ty: &TypeExpr) -> Option<String> {
    match ty {
        TypeExpr::Name(name) => Some(name.text.to_ascii_lowercase()),
        TypeExpr::Array { element, .. } => extract_named_type(&element.value),
        _ => None,
    }
}

struct PouWalker<'a> {
    pf: &'a ParsedFile<'a>,
    pou_name: String,
    pou_key: String,
    local_at: HashMap<String, AtBinding>,
    shadowed: HashSet<String>,
    local_var_types: HashMap<String, String>,
    global_at: &'a HashMap<String, AtBinding>,
    global_var_types: &'a HashMap<String, String>,
    pou_inouts: &'a HashMap<String, PouInOutInfo>,
    writes: &'a mut Vec<OutputWrite>,
}

fn collect_pou_writes(
    pf: &ParsedFile<'_>,
    pou: &Pou,
    global_at: &HashMap<String, AtBinding>,
    global_var_types: &HashMap<String, String>,
    pou_inouts: &HashMap<String, PouInOutInfo>,
    writes: &mut Vec<OutputWrite>,
) {
    let mut local_at = HashMap::new();
    let mut shadowed = HashSet::new();
    let mut local_var_types = HashMap::new();

    for section in &pou.sections {
        if section.kind == SectionKind::External {
            continue;
        }
        collect_at_and_types(&section.declarations, &mut local_at, &mut local_var_types);
        for decl in &section.declarations {
            let is_output_at = matches!(
                &decl.at,
                Some(Node { value: Ok(addr), .. }) if addr.area == Area::Output
            );
            if !is_output_at {
                for name in &decl.names {
                    shadowed.insert(name.text.to_ascii_lowercase());
                }
            }
        }
    }

    let mut walker = PouWalker {
        pf,
        pou_name: pou.name.text.to_string(),
        pou_key: pou.name.text.to_ascii_lowercase(),
        local_at,
        shadowed,
        local_var_types,
        global_at,
        global_var_types,
        pou_inouts,
        writes,
    };
    walker.walk_stmts(&pou.body);
}

impl<'a> PouWalker<'a> {
    fn walk_stmts(&mut self, stmts: &[Node<Stmt>]) {
        for stmt in stmts {
            match &stmt.value {
                Stmt::Assign { target, value } => {
                    self.record_write(target);
                    self.walk_expr(value);
                }
                Stmt::Call(call) => self.walk_call(call),
                Stmt::If {
                    branches,
                    otherwise,
                } => {
                    for (cond, body) in branches {
                        self.walk_expr(cond);
                        self.walk_stmts(body);
                    }
                    if let Some(body) = otherwise {
                        self.walk_stmts(body);
                    }
                }
                Stmt::Case {
                    selector,
                    branches,
                    otherwise,
                } => {
                    self.walk_expr(selector);
                    for branch in branches {
                        self.walk_stmts(&branch.body);
                    }
                    if let Some(body) = otherwise {
                        self.walk_stmts(body);
                    }
                }
                Stmt::For {
                    from, to, by, body, ..
                } => {
                    self.walk_expr(from);
                    self.walk_expr(to);
                    if let Some(step) = by {
                        self.walk_expr(step);
                    }
                    self.walk_stmts(body);
                }
                Stmt::While { condition, body } => {
                    self.walk_expr(condition);
                    self.walk_stmts(body);
                }
                Stmt::Repeat { body, until } => {
                    self.walk_stmts(body);
                    self.walk_expr(until);
                }
                Stmt::Exit | Stmt::Continue | Stmt::Return | Stmt::Empty | Stmt::Bad(_) => {}
            }
        }
    }

    fn walk_expr(&mut self, expr: &Node<Expr>) {
        match &expr.value {
            Expr::Call(call) => self.walk_call(call),
            Expr::Unary(_, inner) | Expr::Brackets(inner) => self.walk_expr(inner),
            Expr::Chain { first, rest } => {
                self.walk_expr(first);
                for (_, rhs) in rest {
                    self.walk_expr(rhs);
                }
            }
            Expr::Variable(var) => {
                for step in &var.steps {
                    if let Step::Index(indices) = &step.value {
                        for idx in indices {
                            self.walk_expr(idx);
                        }
                    }
                }
            }
            Expr::Literal(_) | Expr::Address(_) | Expr::EnumValue(_, _) | Expr::Bad(_) => {}
        }
    }

    fn walk_call(&mut self, call: &Call) {
        for step in &call.target.steps {
            if let Step::Index(indices) = &step.value {
                for idx in indices {
                    self.walk_expr(idx);
                }
            }
        }
        let callee_info = self.resolve_callee(call);
        for (idx, arg) in call.arguments.iter().enumerate() {
            if arg.is_output {
                self.record_write(&arg.value);
            } else if let Some(info) = callee_info {
                let is_inout = match &arg.name {
                    Some(name) => info.inout_names.contains(&name.text.to_ascii_lowercase()),
                    None => info.positional_inouts.get(idx).copied().unwrap_or(false),
                };
                if is_inout {
                    self.record_write(&arg.value);
                }
            }
            self.walk_expr(&arg.value);
        }
    }

    fn resolve_callee(&self, call: &Call) -> Option<&'a PouInOutInfo> {
        let name_key = call.target.name.text.to_ascii_lowercase();
        let all_indexes = call
            .target
            .steps
            .iter()
            .all(|s| matches!(s.value, Step::Index(_)));
        if all_indexes {
            if let Some(ty_name) = self.local_var_types.get(&name_key).or_else(|| {
                (!self.shadowed.contains(&name_key))
                    .then(|| self.global_var_types.get(&name_key))
                    .flatten()
            }) {
                if let Some(info) = self.pou_inouts.get(ty_name) {
                    return Some(info);
                }
            }
        }
        if call.target.steps.is_empty() {
            return self.pou_inouts.get(&name_key);
        }
        None
    }

    fn record_write(&mut self, mut node: &Node<Expr>) {
        while let Expr::Brackets(inner) = &node.value {
            node = inner;
        }
        let (line, column) = self
            .pf
            .lines
            .position(&self.pf.source.text, node.span.start);
        match &node.value {
            Expr::Address(addr) if addr.area == Area::Output => {
                let bytes = output_bytes_of(*addr, None);
                if bytes.is_empty() {
                    return;
                }
                let text = format_lang_address(*addr);
                self.writes.push(OutputWrite {
                    pou_name: self.pou_name.clone(),
                    pou_key: self.pou_key.clone(),
                    via: WriteVia::Direct(text.clone()),
                    via_display: text,
                    file: self.pf.source.path.clone(),
                    line: line as usize,
                    column,
                    bytes,
                });
            }
            Expr::Variable(var) => {
                let bit_step = match var.steps.as_slice() {
                    [] => None,
                    [step] => match step.value {
                        Step::Bit(bit) => Some(bit),
                        _ => return,
                    },
                    _ => return,
                };
                let key = var.name.text.to_ascii_lowercase();
                let binding = self.local_at.get(&key).or_else(|| {
                    (!self.shadowed.contains(&key))
                        .then(|| self.global_at.get(&key))
                        .flatten()
                });
                let Some(binding) = binding else {
                    return;
                };
                let bytes = output_bytes_of(binding.addr, bit_step);
                if bytes.is_empty() {
                    return;
                }
                self.writes.push(OutputWrite {
                    pou_name: self.pou_name.clone(),
                    pou_key: self.pou_key.clone(),
                    via: WriteVia::Var(key),
                    via_display: format!(
                        "{} ({})",
                        binding.display_name,
                        format_lang_address(binding.addr)
                    ),
                    file: self.pf.source.path.clone(),
                    line: line as usize,
                    column,
                    bytes,
                });
            }
            _ => {}
        }
    }
}

fn output_bytes_of(addr: LangAddress, bit_step: Option<u32>) -> Vec<(u8, u8)> {
    if addr.area != Area::Output {
        return Vec::new();
    }
    if let Some(bit) = bit_step {
        let byte = addr.byte.saturating_add(bit / 8);
        if (byte as usize) < OUTPUT_BYTES {
            return vec![(byte as u8, 1u8 << (bit % 8))];
        }
        return Vec::new();
    }
    match addr.size {
        AddressSize::Bit => {
            if (addr.byte as usize) < OUTPUT_BYTES && addr.bit < 8 {
                vec![(addr.byte as u8, 1u8 << addr.bit)]
            } else {
                Vec::new()
            }
        }
        AddressSize::Byte | AddressSize::Word | AddressSize::Double => {
            let len = addr.size.bytes();
            (addr.byte..addr.byte + len)
                .filter(|&b| (b as usize) < OUTPUT_BYTES)
                .map(|b| (b as u8, 0xFF))
                .collect()
        }
    }
}

fn format_overlap_address(
    prev: &OutputWrite,
    current: &OutputWrite,
    first_byte: u8,
    first_bit: u8,
) -> String {
    if first_byte >= 64 {
        return format!("%QW{}", first_byte & !1);
    }
    let mut byte_mask = 0u8;
    for &(b1, m1) in &prev.bytes {
        if b1 != first_byte {
            continue;
        }
        for &(b2, m2) in &current.bytes {
            if b2 == first_byte {
                byte_mask |= m1 & m2;
            }
        }
    }
    if byte_mask.count_ones() <= 1 {
        format!("%QX{first_byte}.{first_bit}")
    } else {
        format!("%QB{first_byte}")
    }
}

// ---------------------------------------------------------------------------
// Line number helpers for `machine.toml` and `tags.toml`
// ---------------------------------------------------------------------------

#[derive(Default)]
struct MachineLines {
    slots: HashMap<u32, usize>,
    safe_outputs: HashMap<ProjectAddress, usize>,
}

fn line_of(text: &str, position: usize) -> usize {
    let before = &text.as_bytes()[..position.min(text.len())];
    1 + before.iter().filter(|&&b| b == b'\n').count()
}

fn read_machine_lines(project: &Project) -> MachineLines {
    #[derive(Deserialize)]
    struct MachineSpanFile {
        #[serde(default)]
        rack: RackSpanFile,
        #[serde(default)]
        safe_outputs: BTreeMap<Spanned<String>, toml::Value>,
    }
    #[derive(Default, Deserialize)]
    struct RackSpanFile {
        #[serde(default)]
        slots: Vec<SlotSpanFile>,
    }
    #[derive(Deserialize)]
    struct SlotSpanFile {
        slot: Spanned<u32>,
        module: Option<Spanned<String>>,
    }

    let text = fs::read_to_string(project.root.join("machine.toml")).unwrap_or_default();
    let Ok(file) = toml::from_str::<MachineSpanFile>(&text) else {
        return MachineLines::default();
    };
    let mut result = MachineLines::default();
    for slot in file.rack.slots {
        let pos = slot
            .module
            .as_ref()
            .map_or(slot.slot.span().start, |m| m.span().start);
        result
            .slots
            .insert(*slot.slot.get_ref(), line_of(&text, pos));
    }
    for (key, _) in file.safe_outputs {
        if let Ok(addr) = key.get_ref().parse::<ProjectAddress>() {
            result
                .safe_outputs
                .insert(addr, line_of(&text, key.span().start));
        }
    }
    result
}

fn read_tag_lines(project: &Project) -> Vec<usize> {
    #[derive(Deserialize)]
    struct TagsSpanFile {
        #[serde(default)]
        tags: Vec<TagSpanFile>,
    }
    #[derive(Deserialize)]
    struct TagSpanFile {
        name: Spanned<String>,
        address: Option<Spanned<String>>,
    }

    let text = fs::read_to_string(project.root.join("tags.toml")).unwrap_or_default();
    let Ok(file) = toml::from_str::<TagsSpanFile>(&text) else {
        return Vec::new();
    };
    file.tags
        .into_iter()
        .map(|entry| {
            let pos = entry
                .address
                .as_ref()
                .map_or(entry.name.span().start, |a| a.span().start);
            line_of(&text, pos)
        })
        .collect()
}
