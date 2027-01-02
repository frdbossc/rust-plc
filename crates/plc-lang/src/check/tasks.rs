//! Whole-project checks across tasks: E0314, W0106 and W0107 (chapter 16.3 and 16.4 of
//! `docs/language.md`).

use std::collections::{BTreeMap, HashMap, HashSet};

use plc_vm::memory::{Area, OUTPUT_BYTES};

use super::super::ast::PouKind;
use super::super::codes;
use super::super::literal::{Address, AddressSize};
use super::super::source::{FileId, Problem, Span};
use super::super::tree::{
    Argument, Base, Call, Checked, Class, Expression, ExpressionKind, Place, PouId, Statement,
    StatementKind, Step, Target,
};
use super::super::types::Type;
use super::super::TaskSpec;

/// A resolved task with its PROGRAM indices in [`Checked::pous`].
struct ResolvedTask<'a> {
    index: usize,
    spec: &'a TaskSpec,
    programs: Vec<usize>,
    /// All POUs reachable from `programs` (including `programs` themselves).
    reachable: HashSet<usize>,
}

/// A variable that can be written as a whole by one task and read in parts by another.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum SharedVar {
    Global(u32),
    Program(PouId, u32),
}

/// Identifies a global block instance (or sub-member) for R-16.3.4.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum KeyStep {
    Member(u32),
    IndexConst(Vec<i128>),
    IndexAny,
}

impl KeyStep {
    fn overlaps(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Member(a), Self::Member(b)) => a == b,
            (Self::IndexConst(a), Self::IndexConst(b)) => a == b,
            (Self::IndexAny, Self::IndexConst(_) | Self::IndexAny)
            | (Self::IndexConst(_), Self::IndexAny) => true,
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct InstanceKey {
    global: u32,
    path: Vec<KeyStep>,
}

impl InstanceKey {
    fn overlaps(&self, other: &Self) -> bool {
        if self.global != other.global {
            return false;
        }
        self.path
            .iter()
            .zip(&other.path)
            .all(|(a, b)| a.overlaps(b))
    }
}

/// Checks R-16.3.3 (W0106), R-16.3.4 (E0314), R-16.3.6 (W0107) and R-16.4.4 (E0314).
pub fn check_tasks(checked: &Checked, tasks: &[TaskSpec]) -> Vec<Problem> {
    if tasks.len() < 2 {
        return Vec::new();
    }
    let resolved = resolve(checked, tasks);
    if resolved.len() < 2 {
        return Vec::new();
    }
    let in_out_writes = written_in_outs(checked);
    let mut problems = Vec::new();
    check_outputs(checked, &resolved, &in_out_writes, &mut problems);
    let instance_errors = check_instances(checked, &resolved, &mut problems);
    check_shared_writes(
        checked,
        &resolved,
        &in_out_writes,
        &instance_errors,
        &mut problems,
    );
    check_torn_reads(checked, &resolved, &mut problems);
    problems
}

fn resolve<'a>(checked: &Checked, tasks: &'a [TaskSpec]) -> Vec<ResolvedTask<'a>> {
    let mut prog_by_name: HashMap<String, usize> = HashMap::new();
    for (i, pou) in checked.pous.iter().enumerate() {
        if pou.kind == PouKind::Program {
            prog_by_name.insert(pou.name.to_ascii_lowercase(), i);
        }
    }
    tasks
        .iter()
        .enumerate()
        .map(|(index, spec)| {
            let programs: Vec<usize> = spec
                .programs
                .iter()
                .filter_map(|name| prog_by_name.get(&name.to_ascii_lowercase()).copied())
                .collect();
            let reached = programs
                .iter()
                .flat_map(|program| &checked.reached[*program]);
            let reachable = reached.map(|id| id.0 as usize).collect();
            ResolvedTask {
                index,
                spec,
                programs,
                reachable,
            }
        })
        .collect()
}

/// For each POU (in `checked.order`), which of its `VAR_IN_OUT` local variable indices it writes
/// (directly or by forwarding to another POU that writes it).
fn written_in_outs(checked: &Checked) -> Vec<HashSet<u32>> {
    let mut written = vec![HashSet::new(); checked.pous.len()];
    // The versions of a method can stand behind the POU that calls them, and calls can come back.
    let max_passes = checked.pous.len().max(1);
    for _ in 0..max_passes {
        let mut changed = false;
        for &PouId(id) in &checked.order {
            let pou_idx = id as usize;
            let pou = &checked.pous[pou_idx];
            let mut set = HashSet::new();
            collect_local_in_out_writes(&pou.body, pou_idx, checked, &written, &mut set);
            if set != written[pou_idx] {
                written[pou_idx] = set;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    written
}

fn collect_local_in_out_writes(
    stmts: &[Statement],
    pou_idx: usize,
    checked: &Checked,
    callee_written: &[HashSet<u32>],
    out: &mut HashSet<u32>,
) {
    let pou = &checked.pous[pou_idx];
    let mark_if_in_out = |place: &Place, out: &mut HashSet<u32>| {
        if let Base::Local(i) = place.base {
            if pou.variables.get(i as usize).map(|v| v.class) == Some(Class::InOut) {
                out.insert(i);
            }
        }
    };
    for stmt in stmts {
        match &stmt.kind {
            StatementKind::Assign { to, value } => {
                mark_if_in_out(to, out);
                collect_expr_in_out_writes(value, pou_idx, checked, callee_written, out);
                collect_place_expr_in_out_writes(to, pou_idx, checked, callee_written, out);
            }
            StatementKind::Call(call) => {
                collect_call_in_out_writes(call, pou_idx, checked, callee_written, out);
            }
            StatementKind::Evaluate(expr) => {
                collect_expr_in_out_writes(expr, pou_idx, checked, callee_written, out);
            }
            StatementKind::If {
                branches,
                otherwise,
            } => {
                for (cond, body) in branches {
                    collect_expr_in_out_writes(cond, pou_idx, checked, callee_written, out);
                    collect_local_in_out_writes(body, pou_idx, checked, callee_written, out);
                }
                collect_local_in_out_writes(otherwise, pou_idx, checked, callee_written, out);
            }
            StatementKind::Case {
                selector,
                branches,
                otherwise,
            } => {
                collect_expr_in_out_writes(selector, pou_idx, checked, callee_written, out);
                for branch in branches {
                    collect_local_in_out_writes(
                        &branch.body,
                        pou_idx,
                        checked,
                        callee_written,
                        out,
                    );
                }
                collect_local_in_out_writes(otherwise, pou_idx, checked, callee_written, out);
            }
            StatementKind::For {
                from, to, by, body, ..
            } => {
                collect_expr_in_out_writes(from, pou_idx, checked, callee_written, out);
                collect_expr_in_out_writes(to, pou_idx, checked, callee_written, out);
                collect_expr_in_out_writes(by, pou_idx, checked, callee_written, out);
                collect_local_in_out_writes(body, pou_idx, checked, callee_written, out);
            }
            StatementKind::While { condition, body } => {
                collect_expr_in_out_writes(condition, pou_idx, checked, callee_written, out);
                collect_local_in_out_writes(body, pou_idx, checked, callee_written, out);
            }
            StatementKind::Repeat { body, until } => {
                collect_local_in_out_writes(body, pou_idx, checked, callee_written, out);
                collect_expr_in_out_writes(until, pou_idx, checked, callee_written, out);
            }
            StatementKind::Exit | StatementKind::Continue | StatementKind::Return => {}
        }
    }
}

fn collect_place_expr_in_out_writes(
    place: &Place,
    pou_idx: usize,
    checked: &Checked,
    callee_written: &[HashSet<u32>],
    out: &mut HashSet<u32>,
) {
    for step in &place.steps {
        if let Step::Index(indexes) = step {
            for idx in indexes {
                collect_expr_in_out_writes(idx, pou_idx, checked, callee_written, out);
            }
        }
    }
}

fn collect_expr_in_out_writes(
    expr: &Expression,
    pou_idx: usize,
    checked: &Checked,
    callee_written: &[HashSet<u32>],
    out: &mut HashSet<u32>,
) {
    match &expr.kind {
        ExpressionKind::Const(_) => {}
        ExpressionKind::Load(place) | ExpressionKind::Link(place) => {
            collect_place_expr_in_out_writes(place, pou_idx, checked, callee_written, out);
        }
        ExpressionKind::Negate(inner)
        | ExpressionKind::Not(inner)
        | ExpressionKind::Convert(inner)
        | ExpressionKind::ConvertTo(inner)
        | ExpressionKind::Cast(inner) => {
            collect_expr_in_out_writes(inner, pou_idx, checked, callee_written, out);
        }
        ExpressionKind::Chain { first, rest } => {
            collect_expr_in_out_writes(first, pou_idx, checked, callee_written, out);
            for link in rest {
                collect_expr_in_out_writes(&link.right, pou_idx, checked, callee_written, out);
            }
        }
        ExpressionKind::Call(call) => {
            collect_call_in_out_writes(call, pou_idx, checked, callee_written, out);
        }
        ExpressionKind::Standard { arguments, .. } => {
            for arg in arguments {
                collect_expr_in_out_writes(arg, pou_idx, checked, callee_written, out);
            }
        }
    }
}

/// The POUs that the call can run: all versions when it isn't known which one. None for a
/// standard block.
fn callees(call: &Call, checked: &Checked) -> Vec<usize> {
    match &call.target {
        Target::Function(id) | Target::Block(id, _) | Target::SuperBody(id) => vec![id.0 as usize],
        Target::Standard(..) => Vec::new(),
        Target::Method {
            version: Some(id), ..
        } => vec![id.0 as usize],
        Target::VirtualBlock { family, .. } | Target::Method { family, .. } => {
            let versions = checked.families[family.0 as usize].versions.iter();
            versions.map(|(_, callee)| callee.0 as usize).collect()
        }
    }
}

/// Whether one of them writes this `VAR_IN_OUT`.
fn writes_in_out(
    call: &Call,
    callees: &[usize],
    variable: u32,
    checked: &Checked,
    written: &[HashSet<u32>],
) -> bool {
    let declared = match &call.target {
        Target::VirtualBlock { block, .. } => block.0 as usize,
        Target::Method { declared, .. } => declared.0 as usize,
        Target::Function(id) | Target::Block(id, _) | Target::SuperBody(id) => id.0 as usize,
        Target::Standard(..) => return false,
    };
    callees.iter().any(|callee| {
        let variable = checked.parameter_in(declared, variable, *callee);
        variable.is_some_and(|variable| written[*callee].contains(&variable))
    })
}

fn collect_call_in_out_writes(
    call: &Call,
    pou_idx: usize,
    checked: &Checked,
    callee_written: &[HashSet<u32>],
    out: &mut HashSet<u32>,
) {
    let pou = &checked.pous[pou_idx];
    match &call.target {
        Target::Function(_) | Target::SuperBody(_) => {}
        Target::Block(_, place)
        | Target::Standard(_, place)
        | Target::VirtualBlock { place, .. }
        | Target::Method { place, .. } => {
            collect_place_expr_in_out_writes(place, pou_idx, checked, callee_written, out);
        }
    }
    let callees = callees(call, checked);
    if let Target::SuperBody(base) = &call.target {
        // The body of the other block has the VAR_IN_OUT of this one.
        let base = base.0 as usize;
        let written = callee_written[base].iter();
        out.extend(written.filter_map(|i| checked.parameter_in(base, *i, pou_idx)));
    }
    for arg in &call.arguments {
        match arg {
            Argument::Input { value, .. } => {
                collect_expr_in_out_writes(value, pou_idx, checked, callee_written, out);
            }
            Argument::InOut { variable, place } => {
                collect_place_expr_in_out_writes(place, pou_idx, checked, callee_written, out);
                let written = writes_in_out(call, &callees, *variable, checked, callee_written);
                if written {
                    if let Base::Local(i) = place.base {
                        if pou.variables.get(i as usize).map(|v| v.class) == Some(Class::InOut) {
                            out.insert(i);
                        }
                    }
                }
            }
        }
    }
    for output in &call.outputs {
        collect_place_expr_in_out_writes(&output.to, pou_idx, checked, callee_written, out);
        if let Base::Local(i) = output.to.base {
            if pou.variables.get(i as usize).map(|v| v.class) == Some(Class::InOut) {
                out.insert(i);
            }
        }
    }
}

/// Walks every statement and expression in `stmts`, calling `on_write(place, span, is_whole)` and
/// `on_instance(place, span)`.
fn walk_writes_and_instances(
    stmts: &[Statement],
    pou_idx: usize,
    checked: &Checked,
    in_out_writes: &[HashSet<u32>],
    on_write: &mut impl FnMut(&Place, Span, bool, bool),
    on_instance: &mut impl FnMut(&Place, Span),
) {
    for stmt in stmts {
        match &stmt.kind {
            StatementKind::Assign { to, value } => {
                let is_whole = to.steps.is_empty() && to.bit.is_none();
                on_write(to, stmt.span, is_whole, false);
                walk_place_exprs(to, pou_idx, checked, in_out_writes, on_write, on_instance);
                walk_expr(
                    value,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
            }
            StatementKind::Call(call) => {
                walk_call(call, pou_idx, checked, in_out_writes, on_write, on_instance);
            }
            StatementKind::Evaluate(expr) => {
                walk_expr(expr, pou_idx, checked, in_out_writes, on_write, on_instance);
            }
            StatementKind::If {
                branches,
                otherwise,
            } => {
                for (cond, body) in branches {
                    walk_expr(cond, pou_idx, checked, in_out_writes, on_write, on_instance);
                    walk_writes_and_instances(
                        body,
                        pou_idx,
                        checked,
                        in_out_writes,
                        on_write,
                        on_instance,
                    );
                }
                walk_writes_and_instances(
                    otherwise,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
            }
            StatementKind::Case {
                selector,
                branches,
                otherwise,
            } => {
                walk_expr(
                    selector,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
                for branch in branches {
                    walk_writes_and_instances(
                        &branch.body,
                        pou_idx,
                        checked,
                        in_out_writes,
                        on_write,
                        on_instance,
                    );
                }
                walk_writes_and_instances(
                    otherwise,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
            }
            StatementKind::For {
                from, to, by, body, ..
            } => {
                walk_expr(from, pou_idx, checked, in_out_writes, on_write, on_instance);
                walk_expr(to, pou_idx, checked, in_out_writes, on_write, on_instance);
                walk_expr(by, pou_idx, checked, in_out_writes, on_write, on_instance);
                walk_writes_and_instances(
                    body,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
            }
            StatementKind::While { condition, body } => {
                walk_expr(
                    condition,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
                walk_writes_and_instances(
                    body,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
            }
            StatementKind::Repeat { body, until } => {
                walk_writes_and_instances(
                    body,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
                walk_expr(
                    until,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
            }
            StatementKind::Exit | StatementKind::Continue | StatementKind::Return => {}
        }
    }
}

fn walk_place_exprs(
    place: &Place,
    pou_idx: usize,
    checked: &Checked,
    in_out_writes: &[HashSet<u32>],
    on_write: &mut impl FnMut(&Place, Span, bool, bool),
    on_instance: &mut impl FnMut(&Place, Span),
) {
    for step in &place.steps {
        if let Step::Index(indexes) = step {
            for idx in indexes {
                walk_expr(idx, pou_idx, checked, in_out_writes, on_write, on_instance);
            }
        }
    }
}

fn walk_expr(
    expr: &Expression,
    pou_idx: usize,
    checked: &Checked,
    in_out_writes: &[HashSet<u32>],
    on_write: &mut impl FnMut(&Place, Span, bool, bool),
    on_instance: &mut impl FnMut(&Place, Span),
) {
    match &expr.kind {
        ExpressionKind::Const(_) => {}
        ExpressionKind::Load(place) | ExpressionKind::Link(place) => {
            walk_place_exprs(
                place,
                pou_idx,
                checked,
                in_out_writes,
                on_write,
                on_instance,
            );
        }
        ExpressionKind::Negate(inner)
        | ExpressionKind::Not(inner)
        | ExpressionKind::Convert(inner)
        | ExpressionKind::ConvertTo(inner)
        | ExpressionKind::Cast(inner) => {
            walk_expr(
                inner,
                pou_idx,
                checked,
                in_out_writes,
                on_write,
                on_instance,
            );
        }
        ExpressionKind::Chain { first, rest } => {
            walk_expr(
                first,
                pou_idx,
                checked,
                in_out_writes,
                on_write,
                on_instance,
            );
            for link in rest {
                walk_expr(
                    &link.right,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
            }
        }
        ExpressionKind::Call(call) => {
            walk_call(call, pou_idx, checked, in_out_writes, on_write, on_instance);
        }
        ExpressionKind::Standard { arguments, .. } => {
            for arg in arguments {
                walk_expr(arg, pou_idx, checked, in_out_writes, on_write, on_instance);
            }
        }
    }
}

fn walk_call(
    call: &Call,
    pou_idx: usize,
    checked: &Checked,
    in_out_writes: &[HashSet<u32>],
    on_write: &mut impl FnMut(&Place, Span, bool, bool),
    on_instance: &mut impl FnMut(&Place, Span),
) {
    match &call.target {
        Target::Function(_) | Target::SuperBody(_) => {}
        Target::Method { place, .. }
            if matches!(checked.types.get(place.ty), Type::Interface(_)) =>
        {
            walk_place_exprs(
                place,
                pou_idx,
                checked,
                in_out_writes,
                on_write,
                on_instance,
            );
        }
        Target::Block(_, place)
        | Target::Standard(_, place)
        | Target::VirtualBlock { place, .. }
        | Target::Method { place, .. } => {
            on_instance(place, call.span);
            on_write(place, call.span, false, false);
            walk_place_exprs(
                place,
                pou_idx,
                checked,
                in_out_writes,
                on_write,
                on_instance,
            );
        }
    }
    let callees = callees(call, checked);
    // A method is like a FUNCTION here: it has its VAR_IN_OUT only during the call (R-16.3.3).
    let is_block_call = !matches!(call.target, Target::Function(_) | Target::Method { .. });
    for arg in &call.arguments {
        match arg {
            Argument::Input { value, .. } => {
                walk_expr(
                    value,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
            }
            Argument::InOut { variable, place } => {
                walk_place_exprs(
                    place,
                    pou_idx,
                    checked,
                    in_out_writes,
                    on_write,
                    on_instance,
                );
                if checked.types.has_block(place.ty) {
                    on_instance(place, call.span);
                }
                let is_output = output_bits(place, pou_idx, checked).is_some();
                let writes =
                    is_output || writes_in_out(call, &callees, *variable, checked, in_out_writes);
                if writes {
                    let is_whole = place.steps.is_empty() && place.bit.is_none();
                    on_write(place, call.span, is_whole, is_block_call);
                }
            }
        }
    }
    for output in &call.outputs {
        let is_whole = output.to.steps.is_empty() && output.to.bit.is_none();
        on_write(&output.to, call.span, is_whole, false);
        walk_place_exprs(
            &output.to,
            pou_idx,
            checked,
            in_out_writes,
            on_write,
            on_instance,
        );
    }
}

/// Output bits written by a place, if the place addresses `%Q`.
fn output_bits(place: &Place, pou_idx: usize, checked: &Checked) -> Option<(u32, u32, u8)> {
    let address: Address = match place.base {
        Base::Io(addr) => addr,
        Base::Global(i) => checked.globals[i as usize].at?,
        Base::Local(i) => checked.pous[pou_idx].variables[i as usize].at?,
        Base::Program(pou, i) => checked.pous[pou.0 as usize].variables[i as usize].at?,
        Base::This => return None,
    };
    if address.area != Area::Output {
        return None;
    }
    Some(match (address.size, place.bit) {
        (AddressSize::Bit, _) => (address.byte, 1, 1 << address.bit),
        (_, Some(bit)) => (address.byte + u32::from(bit / 8), 1, 1 << (bit % 8)),
        (size, None) => (address.byte, size.bytes(), 0xFF),
    })
}

/// Every place where a POU of the program writes outputs: the POU, where, and the bits by byte of
/// `%Q`. In the order of the source.
#[allow(clippy::type_complexity)]
pub fn output_writes(checked: &Checked) -> Vec<(PouId, Span, Vec<(u8, u8)>)> {
    let in_out_writes = written_in_outs(checked);
    let mut is_reached = vec![false; checked.pous.len()];
    for pou in checked.reached.iter().flatten() {
        is_reached[pou.0 as usize] = true;
    }
    let mut found = Vec::new();
    for (i, pou) in checked.pous.iter().enumerate() {
        if !is_reached[i] {
            continue;
        }
        let mut on_write = |place: &Place, span: Span, _: bool, _: bool| {
            if let Some((start, len, bits)) = output_bits(place, i, checked) {
                let bytes = (start..start + len).filter(|byte| (*byte as usize) < OUTPUT_BYTES);
                let bytes = bytes.map(|byte| (byte as u8, bits)).collect();
                found.push((PouId(i as u32), span, bytes));
            }
        };
        let on_instance = &mut |_: &Place, _| {};
        walk_writes_and_instances(
            &pou.body,
            i,
            checked,
            &in_out_writes,
            &mut on_write,
            on_instance,
        );
    }
    found
}

/// R-16.4.4: an output bit written by two tasks is E0314.
fn check_outputs(
    checked: &Checked,
    tasks: &[ResolvedTask<'_>],
    in_out_writes: &[HashSet<u32>],
    problems: &mut Vec<Problem>,
) {
    // For each (byte, bit), record the first task that writes it.
    let mut owners: HashMap<(usize, u8), (usize, FileId, Span)> = HashMap::new();
    let mut reported: HashSet<(usize, usize, usize)> = HashSet::new();

    for task in tasks {
        let mut mask = [0u8; OUTPUT_BYTES];
        let mut first_span: HashMap<(usize, u8), (FileId, Span)> = HashMap::new();
        let mut pous: Vec<usize> = task.reachable.iter().copied().collect();
        pous.sort_unstable();
        for pou_idx in pous {
            let file = checked.pous[pou_idx].file;
            walk_writes_and_instances(
                &checked.pous[pou_idx].body,
                pou_idx,
                checked,
                in_out_writes,
                &mut |place, span, _, _| {
                    if let Some((start, len, bits)) = output_bits(place, pou_idx, checked) {
                        for b in start..start + len {
                            let b = b as usize;
                            if b < OUTPUT_BYTES {
                                mask[b] |= bits;
                                for bit in 0..8u8 {
                                    if (bits >> bit) & 1 != 0 {
                                        first_span.entry((b, bit)).or_insert((file, span));
                                    }
                                }
                            }
                        }
                    }
                },
                &mut |_, _| {},
            );
        }
        for (byte, &bits) in mask.iter().enumerate() {
            if bits == 0 {
                continue;
            }
            for bit in 0..8u8 {
                if (bits >> bit) & 1 == 0 {
                    continue;
                }
                let &(file, span) = first_span.get(&(byte, bit)).unwrap();
                if let Some(&(other_task, _, _)) = owners.get(&(byte, bit)) {
                    if other_task != task.index && reported.insert((other_task, task.index, byte)) {
                        let addr = format_output(byte, bits, bit);
                        let message = format!(
                            "output {addr} is written by both task '{}' and task '{}'",
                            tasks[other_task].spec.name, task.spec.name
                        );
                        problems.push(Problem {
                            code: codes::SHARED_TASK_RESOURCE,
                            file,
                            span,
                            message,
                            help: Some("assign each output bit to a single task".to_string()),
                        });
                    }
                } else {
                    owners.insert((byte, bit), (task.index, file, span));
                }
            }
        }
    }
}

fn format_output(byte: usize, bits: u8, bit: u8) -> String {
    if bits == 0xFF {
        format!("%QB{byte}")
    } else {
        format!("%QX{byte}.{bit}")
    }
}

/// R-16.3.4: a global instance used by two tasks by name is E0314.
/// Returns the global variable indices that received E0314 so W0106 doesn't duplicate them.
fn check_instances(
    checked: &Checked,
    tasks: &[ResolvedTask<'_>],
    problems: &mut Vec<Problem>,
) -> HashSet<u32> {
    let mut uses: BTreeMap<InstanceKey, Vec<(usize, FileId, Span)>> = BTreeMap::new();
    let empty_in_outs = vec![HashSet::new(); checked.pous.len()];

    for task in tasks {
        let mut pous: Vec<usize> = task.reachable.iter().copied().collect();
        pous.sort_unstable();
        for pou_idx in pous {
            let file = checked.pous[pou_idx].file;
            walk_writes_and_instances(
                &checked.pous[pou_idx].body,
                pou_idx,
                checked,
                &empty_in_outs,
                &mut |_, _, _, _| {},
                &mut |place, span| {
                    let Base::Global(g) = place.base else {
                        return;
                    };
                    let path = place
                        .steps
                        .iter()
                        .map(|step| match step {
                            Step::Member(m) => KeyStep::Member(*m),
                            Step::Index(indexes) => {
                                let consts: Option<Vec<i128>> = indexes
                                    .iter()
                                    .map(|idx| {
                                        let mut cur = idx;
                                        while let ExpressionKind::Convert(inner) = &cur.kind {
                                            cur = inner;
                                        }
                                        match &cur.kind {
                                            ExpressionKind::Const(
                                                super::super::literal::Value::Int(v),
                                            ) => Some(*v),
                                            _ => None,
                                        }
                                    })
                                    .collect();
                                match consts {
                                    Some(values) => KeyStep::IndexConst(values),
                                    None => KeyStep::IndexAny,
                                }
                            }
                        })
                        .collect();
                    let key = InstanceKey { global: g, path };
                    let entry = uses.entry(key).or_default();
                    if !entry.iter().any(|(t, ..)| *t == task.index) {
                        entry.push((task.index, file, span));
                    }
                },
            );
        }
    }

    let keys: Vec<_> = uses.keys().cloned().collect();
    let mut reported: HashSet<(u32, usize, usize)> = HashSet::new();
    let mut errored_globals = HashSet::new();
    for (i, k1) in keys.iter().enumerate() {
        for k2 in &keys[i..] {
            if !k1.overlaps(k2) {
                continue;
            }
            for &(t1, _, _) in &uses[k1] {
                for &(t2, file2, span2) in &uses[k2] {
                    if t1 == t2 {
                        continue;
                    }
                    let (a, b) = if t1 < t2 { (t1, t2) } else { (t2, t1) };
                    if reported.insert((k1.global, a, b)) {
                        errored_globals.insert(k1.global);
                        let name = &checked.globals[k1.global as usize].name;
                        let message = format!(
                            "instance '{name}' is used by both task '{}' and task '{}'",
                            tasks[a].spec.name, tasks[b].spec.name
                        );
                        problems.push(Problem {
                            code: codes::SHARED_TASK_RESOURCE,
                            file: file2,
                            span: span2,
                            message,
                            help: Some(
                                "use an instance of its own in each task, or call it from one task only"
                                    .to_string(),
                            ),
                        });
                    }
                }
            }
        }
    }
    errored_globals
}

/// R-16.3.3: a global variable written by two tasks gives W0106.
fn check_shared_writes(
    checked: &Checked,
    tasks: &[ResolvedTask<'_>],
    in_out_writes: &[HashSet<u32>],
    instance_errors: &HashSet<u32>,
    problems: &mut Vec<Problem>,
) {
    let mut writers: BTreeMap<u32, Vec<(usize, FileId, Span)>> = BTreeMap::new();
    for task in tasks {
        let mut pous: Vec<usize> = task.reachable.iter().copied().collect();
        pous.sort_unstable();
        for pou_idx in pous {
            let file = checked.pous[pou_idx].file;
            walk_writes_and_instances(
                &checked.pous[pou_idx].body,
                pou_idx,
                checked,
                in_out_writes,
                &mut |place, span, _, via_block_in_out| {
                    // Per R-16.3.3: what is written through a VAR_IN_OUT of a block isn't seen.
                    if via_block_in_out {
                        return;
                    }
                    let Base::Global(g) = place.base else {
                        return;
                    };
                    if checked.globals[g as usize].at.is_some() || instance_errors.contains(&g) {
                        return;
                    }
                    let entry = writers.entry(g).or_default();
                    if !entry.iter().any(|(t, ..)| *t == task.index) {
                        entry.push((task.index, file, span));
                    }
                },
                &mut |_, _| {},
            );
        }
    }

    for (g, list) in writers {
        if list.len() >= 2 {
            let (t1, _, _) = list[0];
            let (t2, file, span) = list[1];
            let name = &checked.globals[g as usize].name;
            let message = format!(
                "'{name}' is written by both task '{}' and task '{}'",
                tasks[t1].spec.name, tasks[t2].spec.name
            );
            problems.push(Problem {
                code: codes::SHARED_TASK_WRITE,
                file,
                span,
                message,
                help: Some(
                    "give each shared variable one task that writes it, and let others only read it"
                        .to_string(),
                ),
            });
        }
    }
}

/// R-16.3.6: a variable written as a whole by a faster/earlier task and read in parts at more
/// than one place by a slower/later task that can be put aside gives W0107.
fn check_torn_reads(checked: &Checked, tasks: &[ResolvedTask<'_>], problems: &mut Vec<Problem>) {
    let has_parts = |var: SharedVar| -> bool {
        let ty = match var {
            SharedVar::Global(g) => {
                let v = &checked.globals[g as usize];
                if v.at.is_some() {
                    return false;
                }
                v.ty
            }
            SharedVar::Program(pou, i) => {
                let v = &checked.pous[pou.0 as usize].variables[i as usize];
                if v.at.is_some() || v.class != Class::Var {
                    return false;
                }
                v.ty
            }
        };
        matches!(
            checked.types.get(ty),
            Type::Structure(_)
                | Type::Array { .. }
                | Type::Elementary(
                    plc_vm::Elementary::Byte
                        | plc_vm::Elementary::Word
                        | plc_vm::Elementary::Dword
                        | plc_vm::Elementary::Lword
                )
        )
    };

    // Step 1: find all (task, SharedVar) whole writes.
    let mut whole_writers: BTreeMap<SharedVar, Vec<usize>> = BTreeMap::new();
    let empty_in_outs = vec![HashSet::new(); checked.pous.len()];
    for task in tasks {
        let mut pous: Vec<usize> = task.reachable.iter().copied().collect();
        pous.sort_unstable();
        for pou_idx in pous {
            walk_writes_and_instances(
                &checked.pous[pou_idx].body,
                pou_idx,
                checked,
                &empty_in_outs,
                &mut |place, _, is_whole, _| {
                    if !is_whole {
                        return;
                    }
                    let shared = match place.base {
                        Base::Global(g) => Some(SharedVar::Global(g)),
                        Base::Local(i) if checked.pous[pou_idx].kind == PouKind::Program => {
                            Some(SharedVar::Program(PouId(pou_idx as u32), i))
                        }
                        Base::Program(pou, i) => Some(SharedVar::Program(pou, i)),
                        _ => None,
                    };
                    if let Some(var) = shared.filter(|v| has_parts(*v)) {
                        let list = whole_writers.entry(var).or_default();
                        if !list.contains(&task.index) {
                            list.push(task.index);
                        }
                    }
                },
                &mut |_, _| {},
            );
        }
    }

    if whole_writers.is_empty() {
        return;
    }

    let priority = |t: &ResolvedTask<'_>| (t.spec.every_scans, t.index);

    // Step 2: for each whole-written variable, count part-read places per POU bottom-up
    // (iterating to a fixpoint when dynamic recursion cycles exist).
    // The versions of a method can stand behind the POU that calls them, and calls can come back.
    let max_passes = checked.pous.len().max(1);
    for (var, writers) in whole_writers {
        let mut pou_reads: Vec<(u8, Option<(FileId, Span)>)> = vec![(0, None); checked.pous.len()];
        for _ in 0..max_passes {
            let mut changed = false;
            for &PouId(id) in &checked.order {
                let pou_idx = id as usize;
                let file = checked.pous[pou_idx].file;
                let res = count_block_part_reads(
                    &checked.pous[pou_idx].body,
                    pou_idx,
                    file,
                    var,
                    checked,
                    &pou_reads,
                );
                if res.0 > pou_reads[pou_idx].0
                    || (res.0 == pou_reads[pou_idx].0
                        && pou_reads[pou_idx].1.is_none()
                        && res.1.is_some())
                {
                    pou_reads[pou_idx] = res;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }

        for reader in tasks {
            // Only tasks that can be put aside (every_scans > 1).
            if reader.spec.every_scans <= 1 {
                continue;
            }
            // Must have a writer task that goes before `reader` (R-16.2.2).
            let Some(&writer_idx) = writers
                .iter()
                .find(|&&w| w != reader.index && priority(&tasks[w]) < priority(reader))
            else {
                continue;
            };
            let mut total = 0u8;
            let mut first: Option<(FileId, Span)> = None;
            for &prog in &reader.programs {
                let (count, loc) = pou_reads[prog];
                total = total.saturating_add(count).min(2);
                first = first.or(loc);
            }
            if total >= 2 {
                let (file, span) = first.unwrap();
                let name = match var {
                    SharedVar::Global(g) => checked.globals[g as usize].name.clone(),
                    SharedVar::Program(pou, i) => {
                        let p = &checked.pous[pou.0 as usize];
                        format!("{}.{}", p.name, p.variables[i as usize].name)
                    }
                };
                let message = format!(
                    "parts of '{name}' are read at more than one place in task '{}', while faster task '{}' writes it as a whole",
                    reader.spec.name, tasks[writer_idx].spec.name
                );
                problems.push(Problem {
                    code: codes::TORN_TASK_READ,
                    file,
                    span,
                    message,
                    help: Some(format!(
                        "copy '{name}' into a local variable in one assignment first, then read parts of the copy"
                    )),
                });
            }
        }
    }
}

fn add_reads(
    a: (u8, Option<(FileId, Span)>),
    b: (u8, Option<(FileId, Span)>),
) -> (u8, Option<(FileId, Span)>) {
    (a.0.saturating_add(b.0).min(2), a.1.or(b.1))
}

fn max_reads(
    a: (u8, Option<(FileId, Span)>),
    b: (u8, Option<(FileId, Span)>),
) -> (u8, Option<(FileId, Span)>) {
    if a.0 >= b.0 {
        (a.0, a.1.or(b.1))
    } else {
        (b.0, b.1.or(a.1))
    }
}

fn place_matches_part(place: &Place, pou_idx: usize, var: SharedVar) -> bool {
    let is_part = !place.steps.is_empty() || place.bit.is_some();
    if !is_part {
        return false;
    }
    match (place.base, var) {
        (Base::Global(g), SharedVar::Global(v)) => g == v,
        (Base::Program(p, i), SharedVar::Program(vp, vi)) => p == vp && i == vi,
        (Base::Local(i), SharedVar::Program(vp, vi)) => pou_idx == vp.0 as usize && i == vi,
        _ => false,
    }
}

fn count_block_part_reads(
    stmts: &[Statement],
    pou_idx: usize,
    file: FileId,
    var: SharedVar,
    checked: &Checked,
    pou_reads: &[(u8, Option<(FileId, Span)>)],
) -> (u8, Option<(FileId, Span)>) {
    let mut total = (0, None);
    for stmt in stmts {
        let one = count_stmt_part_reads(stmt, pou_idx, file, var, checked, pou_reads);
        total = add_reads(total, one);
        if total.0 >= 2 {
            break;
        }
    }
    total
}

fn count_stmt_part_reads(
    stmt: &Statement,
    pou_idx: usize,
    file: FileId,
    var: SharedVar,
    checked: &Checked,
    pou_reads: &[(u8, Option<(FileId, Span)>)],
) -> (u8, Option<(FileId, Span)>) {
    match &stmt.kind {
        StatementKind::Assign { to, value } => {
            let mut direct = false;
            let mut calls = (0, None);
            scan_place_indexes(
                to,
                pou_idx,
                var,
                checked,
                pou_reads,
                &mut direct,
                &mut calls,
            );
            scan_expr_part_reads(
                value,
                pou_idx,
                var,
                checked,
                pou_reads,
                &mut direct,
                &mut calls,
            );
            let self_read = if direct {
                (1, Some((file, stmt.span)))
            } else {
                (0, None)
            };
            add_reads(self_read, calls)
        }
        StatementKind::Call(call) => {
            let mut direct = false;
            let mut calls = (0, None);
            scan_call_part_reads(
                call,
                pou_idx,
                var,
                checked,
                pou_reads,
                &mut direct,
                &mut calls,
            );
            let self_read = if direct {
                (1, Some((file, stmt.span)))
            } else {
                (0, None)
            };
            add_reads(self_read, calls)
        }
        StatementKind::Evaluate(expr) => {
            let mut direct = false;
            let mut calls = (0, None);
            scan_expr_part_reads(
                expr,
                pou_idx,
                var,
                checked,
                pou_reads,
                &mut direct,
                &mut calls,
            );
            let self_read = if direct {
                (1, Some((file, stmt.span)))
            } else {
                (0, None)
            };
            add_reads(self_read, calls)
        }
        StatementKind::If {
            branches,
            otherwise,
        } => {
            let mut conds = (0, None);
            let mut best = (0, None);
            for (cond, body) in branches {
                let c = count_expr_place(cond, pou_idx, file, var, checked, pou_reads);
                conds = add_reads(conds, c);
                let b = count_block_part_reads(body, pou_idx, file, var, checked, pou_reads);
                best = max_reads(best, add_reads(conds, b));
            }
            let other = count_block_part_reads(otherwise, pou_idx, file, var, checked, pou_reads);
            max_reads(best, add_reads(conds, other))
        }
        StatementKind::Case {
            selector,
            branches,
            otherwise,
        } => {
            let sel = count_expr_place(selector, pou_idx, file, var, checked, pou_reads);
            let mut best =
                count_block_part_reads(otherwise, pou_idx, file, var, checked, pou_reads);
            for branch in branches {
                let b =
                    count_block_part_reads(&branch.body, pou_idx, file, var, checked, pou_reads);
                best = max_reads(best, b);
            }
            add_reads(sel, best)
        }
        StatementKind::For {
            from, to, by, body, ..
        } => {
            let mut direct = false;
            let mut calls = (0, None);
            scan_expr_part_reads(
                from,
                pou_idx,
                var,
                checked,
                pou_reads,
                &mut direct,
                &mut calls,
            );
            scan_expr_part_reads(
                to,
                pou_idx,
                var,
                checked,
                pou_reads,
                &mut direct,
                &mut calls,
            );
            scan_expr_part_reads(
                by,
                pou_idx,
                var,
                checked,
                pou_reads,
                &mut direct,
                &mut calls,
            );
            let header = add_reads(
                if direct {
                    (1, Some((file, stmt.span)))
                } else {
                    (0, None)
                },
                calls,
            );
            let body_reads = count_block_part_reads(body, pou_idx, file, var, checked, pou_reads);
            let in_loop = if body_reads.0 >= 1 {
                (2, body_reads.1)
            } else {
                (0, None)
            };
            add_reads(header, in_loop)
        }
        StatementKind::While { condition, body } => {
            let cond = count_expr_place(condition, pou_idx, file, var, checked, pou_reads);
            let body_reads = count_block_part_reads(body, pou_idx, file, var, checked, pou_reads);
            let both = add_reads(cond, body_reads);
            if both.0 >= 1 {
                (2, both.1)
            } else {
                (0, None)
            }
        }
        StatementKind::Repeat { body, until } => {
            let body_reads = count_block_part_reads(body, pou_idx, file, var, checked, pou_reads);
            let cond = count_expr_place(until, pou_idx, file, var, checked, pou_reads);
            let both = add_reads(body_reads, cond);
            if both.0 >= 1 {
                (2, both.1)
            } else {
                (0, None)
            }
        }
        StatementKind::Exit | StatementKind::Continue | StatementKind::Return => (0, None),
    }
}

fn count_expr_place(
    expr: &Expression,
    pou_idx: usize,
    file: FileId,
    var: SharedVar,
    checked: &Checked,
    pou_reads: &[(u8, Option<(FileId, Span)>)],
) -> (u8, Option<(FileId, Span)>) {
    let mut direct = false;
    let mut calls = (0, None);
    scan_expr_part_reads(
        expr,
        pou_idx,
        var,
        checked,
        pou_reads,
        &mut direct,
        &mut calls,
    );
    let self_read = if direct {
        (1, Some((file, expr.span)))
    } else {
        (0, None)
    };
    add_reads(self_read, calls)
}

fn scan_place_indexes(
    place: &Place,
    pou_idx: usize,
    var: SharedVar,
    checked: &Checked,
    pou_reads: &[(u8, Option<(FileId, Span)>)],
    direct: &mut bool,
    calls: &mut (u8, Option<(FileId, Span)>),
) {
    for step in &place.steps {
        if let Step::Index(indexes) = step {
            for idx in indexes {
                scan_expr_part_reads(idx, pou_idx, var, checked, pou_reads, direct, calls);
            }
        }
    }
}

fn scan_expr_part_reads(
    expr: &Expression,
    pou_idx: usize,
    var: SharedVar,
    checked: &Checked,
    pou_reads: &[(u8, Option<(FileId, Span)>)],
    direct: &mut bool,
    calls: &mut (u8, Option<(FileId, Span)>),
) {
    match &expr.kind {
        ExpressionKind::Const(_) => {}
        ExpressionKind::Load(place) => {
            if place_matches_part(place, pou_idx, var) {
                *direct = true;
            }
            scan_place_indexes(place, pou_idx, var, checked, pou_reads, direct, calls);
        }
        ExpressionKind::Link(place) => {
            scan_place_indexes(place, pou_idx, var, checked, pou_reads, direct, calls);
        }
        ExpressionKind::Negate(inner)
        | ExpressionKind::Not(inner)
        | ExpressionKind::Convert(inner)
        | ExpressionKind::ConvertTo(inner)
        | ExpressionKind::Cast(inner) => {
            scan_expr_part_reads(inner, pou_idx, var, checked, pou_reads, direct, calls);
        }
        ExpressionKind::Chain { first, rest } => {
            scan_expr_part_reads(first, pou_idx, var, checked, pou_reads, direct, calls);
            for link in rest {
                scan_expr_part_reads(&link.right, pou_idx, var, checked, pou_reads, direct, calls);
            }
        }
        ExpressionKind::Call(call) => {
            scan_call_part_reads(call, pou_idx, var, checked, pou_reads, direct, calls);
        }
        ExpressionKind::Standard { arguments, .. } => {
            for arg in arguments {
                scan_expr_part_reads(arg, pou_idx, var, checked, pou_reads, direct, calls);
            }
        }
    }
}

fn scan_call_part_reads(
    call: &Call,
    pou_idx: usize,
    var: SharedVar,
    checked: &Checked,
    pou_reads: &[(u8, Option<(FileId, Span)>)],
    direct: &mut bool,
    calls: &mut (u8, Option<(FileId, Span)>),
) {
    let family_reads = |family: super::super::tree::FamilyId| {
        let mut worst = (0, None);
        if let Some(fam) = checked.families.get(family.0 as usize) {
            for &(_, callable) in &fam.versions {
                worst = max_reads(worst, pou_reads[callable.0 as usize]);
            }
        }
        worst
    };
    match &call.target {
        Target::Function(id) => {
            *calls = add_reads(*calls, pou_reads[id.0 as usize]);
        }
        Target::Block(id, place) => {
            scan_place_indexes(place, pou_idx, var, checked, pou_reads, direct, calls);
            *calls = add_reads(*calls, pou_reads[id.0 as usize]);
        }
        Target::Standard(_, place) => {
            scan_place_indexes(place, pou_idx, var, checked, pou_reads, direct, calls);
        }
        Target::VirtualBlock { family, place, .. } => {
            scan_place_indexes(place, pou_idx, var, checked, pou_reads, direct, calls);
            *calls = add_reads(*calls, family_reads(*family));
        }
        Target::Method {
            family,
            version,
            place,
            ..
        } => {
            scan_place_indexes(place, pou_idx, var, checked, pou_reads, direct, calls);
            if let Some(id) = version {
                *calls = add_reads(*calls, pou_reads[id.0 as usize]);
            } else {
                *calls = add_reads(*calls, family_reads(*family));
            }
        }
        Target::SuperBody(id) => {
            *calls = add_reads(*calls, pou_reads[id.0 as usize]);
        }
    }
    for arg in &call.arguments {
        match arg {
            Argument::Input { value, .. } => {
                scan_expr_part_reads(value, pou_idx, var, checked, pou_reads, direct, calls);
            }
            Argument::InOut { place, .. } => {
                if place_matches_part(place, pou_idx, var) {
                    *direct = true;
                }
                scan_place_indexes(place, pou_idx, var, checked, pou_reads, direct, calls);
            }
        }
    }
    for output in &call.outputs {
        scan_place_indexes(&output.to, pou_idx, var, checked, pou_reads, direct, calls);
    }
}
