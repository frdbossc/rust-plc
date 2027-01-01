//! Calls of POUs and standard blocks.

use std::collections::HashSet;

use plc_vm::{Block, Op};

use super::places::Spot;
use super::values::{has_call, place_has_call, reads};
use super::Emitter;
use crate::ast::PouKind;
use crate::layout::Home;
use crate::tree::{Argument, Base, Call, Class, Expression, Output, Place, Target};
use crate::types::{Layout, TypeId};

/// Where the parameters of a call are.
#[derive(Copy, Clone)]
enum Callee {
    /// Position of a FUNCTION, and where its frame starts in this one.
    Function(usize, u32),
    /// An instance, with its type. For a block of the program also its position.
    Instance(Spot, TypeId, Option<usize>),
}

/// What an argument on the stack is for.
enum Pending {
    Single(Spot, TypeId),
    /// The address of a string with at most this many characters.
    Text(Spot, TypeId, u8),
    Whole(Spot, TypeId),
}

impl<'a> Emitter<'a> {
    /// Calls it. Gives the place of the result.
    ///
    /// The parameters of a FUNCTION are the start of its frame, and lie in this one like a hidden
    /// temporary variable, until [`Emitter::release`]. A call that comes in between, also one in
    /// its own arguments, has its frame behind them.
    pub fn call(&mut self, call: &'a Call) -> Option<Spot> {
        let (callee, instance) = match &call.target {
            Target::Function(pou) => {
                let pou = pou.0 as usize;
                let start = self.frame_start(self.homes.frames[pou].parameters);
                (Callee::Function(pou, start), None)
            }
            Target::Block(pou, place) => {
                let spot = self.instance(place);
                let callee = Callee::Instance(spot, place.ty, Some(pou.0 as usize));
                (callee, Some(place))
            }
            Target::Standard(_, place) => {
                let spot = self.instance(place);
                (Callee::Instance(spot, place.ty, None), Some(place))
            }
            Target::VirtualBlock { .. } | Target::SuperBody(_) | Target::Method { .. } => {
                self.broken();
                return None;
            }
        };
        let in_outs = self.arguments_of(&call.arguments, callee, instance);
        match (callee, &call.target) {
            (Callee::Function(pou, by), _) => {
                self.missing_inputs(pou, by, &call.arguments);
                self.give(pou, in_outs);
                let function = self.numbers[pou];
                self.calls(pou, by);
                self.code.op(Op::Call { function, by });
                // What the arguments needed isn't there any more: the function has used it.
                self.temps.end = u64::from(by) + u64::from(self.homes.frames[pou].parameters);
            }
            (Callee::Instance(spot, ..), Target::Block(pou, _)) => {
                let pou = pou.0 as usize;
                self.give(pou, in_outs);
                self.push(spot);
                let function = self.numbers[pou];
                let by = self.frame_start(0);
                self.calls(pou, by);
                self.code.op(Op::CallFb { function, by });
            }
            (Callee::Instance(spot, ..), Target::Standard(Block::Alarm, place)) => {
                self.push(spot);
                // An ALARM is never an element or a member, so the variable is its declaration.
                let variable = match place.base {
                    Base::Global(i) => self.checked.globals.get(i as usize),
                    Base::Local(i) => self.current().variables.get(i as usize),
                    Base::Program(pou, i) => self
                        .checked
                        .pous
                        .get(pou.0 as usize)
                        .and_then(|pou| pou.variables.get(i as usize)),
                    Base::Io(_) | Base::This => None,
                };
                match variable.and_then(|variable| variable.alarm.as_ref()) {
                    Some(alarm) if place.steps.is_empty() => {
                        let needs_ack = alarm.needs_ack;
                        self.code.op(Op::RunAlarm { needs_ack });
                    }
                    _ => self.broken(),
                }
            }
            (Callee::Instance(spot, ..), Target::Standard(block, _)) => {
                self.push(spot);
                self.code.op(Op::RunBlock { block: *block });
            }
            _ => self.broken(),
        }
        self.outputs(call, callee)
    }

    /// Where the frame of a call starts, with room for its parameters.
    fn frame_start(&mut self, parameters: u32) -> u32 {
        self.take_temp(Layout {
            size: parameters.into(),
            align: 8,
            depth: 0,
        })
    }

    /// Hands the `VAR_IN_OUT` on, just before the call.
    fn give(&mut self, pou: usize, mut in_outs: Vec<(u16, Spot)>) {
        in_outs.sort_unstable_by_key(|(slot, _)| *slot);
        if in_outs.len() != self.homes.frames[pou].in_outs.len() {
            self.broken();
        }
        for (slot, spot) in in_outs {
            self.push(spot);
            self.code.op(Op::RefArg { slot });
        }
    }

    /// The instance of a call. A variable index is evaluated here, once (R-8.4.8).
    fn instance(&mut self, place: &'a Place) -> Spot {
        let spot = self.spot(place);
        self.off_stack(spot, self.layouts.size(place.ty))
    }

    /// The place of a parameter, except of a `VAR_IN_OUT`.
    fn parameter(&mut self, callee: Callee, variable: u32) -> Spot {
        match callee {
            Callee::Function(pou, start) => match self.homes.pous[pou][variable as usize] {
                Home::Frame(offset) => Spot::in_frame(start.saturating_add(offset)),
                _ => {
                    self.broken();
                    Spot::at(0)
                }
            },
            Callee::Instance(spot, ty, _) => spot.plus(self.layouts.offset(ty, variable as usize)),
        }
    }

    fn parameter_type(&mut self, callee: Callee, variable: u32) -> TypeId {
        let i = variable as usize;
        match callee {
            Callee::Function(pou, _) | Callee::Instance(_, _, Some(pou)) => {
                self.checked.pous[pou].variables[i].ty
            }
            Callee::Instance(_, ty, None) => match self.checked.types.get(ty) {
                crate::types::Type::StandardBlock(block) => TypeId::of(block.members()[i].ty),
                _ => {
                    self.broken();
                    TypeId::BOOL
                }
            },
        }
    }

    /// Evaluates all arguments in the order of the source, and then writes them. An argument is
    /// written at once when nobody can see that, so that a long list doesn't fill the stack. Gives
    /// the number and place of each `VAR_IN_OUT`. None of these needs the stack.
    fn arguments_of(
        &mut self,
        arguments: &'a [Argument],
        callee: Callee,
        instance: Option<&'a Place>,
    ) -> Vec<(u16, Spot)> {
        // For each argument, what those behind it do.
        let mut behind = vec![(true, false); arguments.len()];
        for i in (1..arguments.len()).rev() {
            let (is_quiet, calls) = match &arguments[i] {
                Argument::Input { value, .. } => {
                    let is_quiet = self.is_plain(value) && !self.may_read(value, instance);
                    (is_quiet, has_call(value))
                }
                Argument::InOut { place, .. } => {
                    let is_static = self.is_static(place);
                    (is_static, place_has_call(place))
                }
            };
            behind[i - 1] = (behind[i].0 && is_quiet, behind[i].1 || calls);
        }
        let mut pending = Vec::new();
        let mut in_outs = Vec::new();
        for (argument, (is_quiet, calls_later)) in arguments.iter().zip(behind) {
            let next = match argument {
                Argument::InOut { variable, place } => {
                    let len = self.layouts.size(place.ty);
                    let spot = self.spot(place);
                    self.writes(spot, len);
                    let spot = self.off_stack(spot, len);
                    let home = match callee {
                        Callee::Function(pou, _) | Callee::Instance(_, _, Some(pou)) => {
                            self.homes.pous[pou].get(*variable as usize)
                        }
                        Callee::Instance(..) => None,
                    };
                    match home {
                        Some(Home::Ref(slot)) => in_outs.push((*slot, spot)),
                        _ => self.broken(),
                    }
                    continue;
                }
                Argument::Input { variable, value } => {
                    let to = self.parameter(callee, *variable);
                    let ty = value.ty;
                    if self.is_single(ty) {
                        self.value(value);
                        Pending::Single(to, ty)
                    } else {
                        // Another input of the same instance may be what this one reads.
                        let is_changed = arguments.len() > 1 && self.may_read(value, instance);
                        let later = calls_later || is_changed;
                        if self.max_of(ty).is_some() {
                            let text = self.text(value, later);
                            self.push(text.spot);
                            Pending::Text(to, ty, text.max)
                        } else {
                            let from = self.whole(value, later);
                            self.push(from);
                            Pending::Whole(to, ty)
                        }
                    }
                }
            };
            if is_quiet {
                self.write_argument(next);
            } else {
                pending.push(next);
            }
        }
        while let Some(argument) = pending.pop() {
            self.write_argument(argument);
        }
        in_outs
    }

    /// Takes an argument from the stack.
    fn write_argument(&mut self, argument: Pending) {
        match argument {
            Pending::Single(to, ty) => self.store(to, ty),
            Pending::Text(to, ty, src) => {
                self.push(to);
                let dst = self.length_of(ty);
                self.code.op(Op::StrCopy { dst, src });
            }
            Pending::Whole(to, ty) => {
                self.push(to);
                self.copy(ty);
            }
        }
    }

    /// Whether the place needs no calculation.
    fn is_static(&self, place: &Place) -> bool {
        let types = &self.checked.types;
        place.steps.iter().all(|step| match step {
            crate::tree::Step::Member(_) => true,
            crate::tree::Step::Index(indexes) => {
                let mut indexes = indexes.iter();
                indexes.all(|i| crate::consts::integer_value(types, i).is_some())
            }
        })
    }

    /// Whether the value may come from the memory of the instance. In doubt it is yes.
    fn may_read(&self, value: &Expression, instance: Option<&Place>) -> bool {
        let Some(instance) = instance else {
            return false;
        };
        let instance_is_ref = self.is_ref(instance.base);
        reads(value, &mut |place| {
            if place.base == instance.base {
                return true;
            }
            match place.base {
                Base::Io(_) => false,
                // Such a variable is never in an instance.
                Base::Local(i)
                    if matches!(
                        self.current().variables[i as usize].class,
                        Class::Temp | Class::Constant
                    ) =>
                {
                    false
                }
                _ => instance_is_ref || self.is_ref(place.base),
            }
        })
    }

    /// The inputs of a FUNCTION that the call leaves out (R-8.3.2).
    fn missing_inputs(&mut self, pou: usize, start: u32, arguments: &[Argument]) {
        let variables = &self.checked.pous[pou].variables;
        // A FUNCTION can have many more variables than inputs, and many calls.
        let inputs = self.input_lists.entry(pou).or_insert_with(|| {
            let all = variables.iter().enumerate();
            let inputs = all.filter(|(_, v)| v.class == Class::Input);
            inputs.map(|(position, _)| position).collect()
        });
        let inputs = inputs.clone();
        let given: HashSet<usize> = arguments
            .iter()
            .filter_map(|argument| match argument {
                Argument::Input { variable, .. } => Some(*variable as usize),
                Argument::InOut { .. } => None,
            })
            .collect();
        for position in inputs.iter().copied().filter(|i| !given.contains(i)) {
            let variable = &variables[position];
            let to = self.parameter(Callee::Function(pou, start), position as u32);
            let key = (pou, position);
            let source = match self.inputs.get(&key) {
                Some(source) => *source,
                None => {
                    let bytes = self.starts.bytes(variable.ty, &variable.start);
                    let source = self.start_source(variable, bytes);
                    self.inputs.insert(key, source);
                    source
                }
            };
            self.start_value(to, variable, source);
        }
    }

    /// Copies the outputs with `=>` (R-8.1.6). Gives the place of the result.
    fn outputs(&mut self, call: &'a Call, callee: Callee) -> Option<Spot> {
        let result = match callee {
            Callee::Function(pou, _) => {
                let called = &self.checked.pous[pou];
                debug_assert_eq!(called.kind, PouKind::Function);
                let first = called.variables.first();
                let first = first.filter(|v| v.class == Class::Result);
                first.map(|_| self.parameter(callee, 0))
            }
            Callee::Instance(..) => None,
        };
        // An index may call something that calls the same instance again, which changes what isn't
        // copied yet. The outputs of a FUNCTION are only those of this call.
        let is_changed = matches!(callee, Callee::Instance(..))
            && call.outputs.iter().any(|output| place_has_call(&output.to));
        let mut from: Vec<Spot> = Vec::with_capacity(call.outputs.len());
        for output in &call.outputs {
            let spot = self.parameter(callee, output.variable);
            let spot = match is_changed {
                true => {
                    let ty = self.parameter_type(callee, output.variable);
                    self.kept(spot, ty)
                }
                false => spot,
            };
            from.push(spot);
        }
        for (output, from) in call.outputs.iter().zip(from) {
            self.copy_output(output, from);
        }
        result
    }

    /// A copy in a hidden temporary variable.
    fn kept(&mut self, spot: Spot, ty: TypeId) -> Spot {
        let temp = self.temp_for(ty);
        if self.is_single(ty) {
            self.load(spot, ty);
            self.store(temp, ty);
        } else {
            self.push(spot);
            self.push(temp);
            self.copy(ty);
        }
        temp
    }

    fn copy_output(&mut self, output: &'a Output, from: Spot) {
        let (ty, to) = (output.ty, &output.to);
        let target = match to.bit {
            Some(_) => TypeId::BOOL,
            None => to.ty,
        };
        if self.is_single(ty) {
            self.load(from, ty);
            self.convert(ty, target);
            let spot = self.spot(to);
            return self.store(spot, target);
        }
        self.push(from);
        let spot = self.spot(to);
        self.push(spot);
        match (self.max_of(ty), self.max_of(target)) {
            (Some(src), Some(dst)) => self.code.op(Op::StrCopy { dst, src }),
            _ => self.copy(ty),
        }
    }
}
