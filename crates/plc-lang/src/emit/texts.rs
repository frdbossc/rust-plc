//! Strings, structures and arrays: values that stand in the memory. On the stack is only their
//! address.

use plc_vm::memory::MAX_TEXT;
use plc_vm::{Elementary, IndexTable, Op};

use super::places::Spot;
use super::values::{place_has_call, Argument};
use super::Emitter;
use crate::literal::Value;
use crate::stdlib::Function;
use crate::tree::{Expression, ExpressionKind, Place};
use crate::types::{Layout, Type, TypeId};

/// A string in the memory, of which at most `max` characters count. Nothing is on the stack
/// for it, except the address when the place is [`Location::Stack`](super::places::Location).
#[derive(Copy, Clone, Debug)]
pub struct Text {
    pub spot: Spot,
    pub max: u8,
}

/// Where an instruction writes a string.
#[derive(Copy, Clone)]
enum Target<'a> {
    Hidden(Text),
    /// The variable, and its maximum length.
    Place(&'a Place, u8),
}

impl Target<'_> {
    fn max(self) -> u8 {
        match self {
            Self::Hidden(text) => text.max,
            Self::Place(_, max) => max,
        }
    }
}

const fn text_layout(max: u8) -> Layout {
    Layout {
        size: max as u64 + 1,
        align: 1,
        depth: 0,
    }
}

impl<'a> Emitter<'a> {
    pub fn max_of(&self, ty: TypeId) -> Option<u8> {
        match self.checked.types.get(ty) {
            Type::Text(max) => Some(*max),
            _ => None,
        }
    }

    /// As [`Emitter::max_of`], where nothing else than a string can stand.
    pub fn length_of(&mut self, ty: TypeId) -> u8 {
        self.max_of(ty).unwrap_or_else(|| {
            self.broken();
            1
        })
    }

    fn hidden_text(&mut self, max: u8) -> Text {
        let spot = self.temp(text_layout(max));
        Text { spot, max }
    }

    /// Copies a string to a hidden temporary variable.
    fn keep(&mut self, text: Text) -> Text {
        self.push(text.spot);
        let temp = self.hidden_text(text.max);
        self.push(temp.spot);
        self.code.op(Op::StrCopy {
            dst: temp.max,
            src: text.max,
        });
        temp
    }

    /// Finds or makes a string. With `later`, a FUNCTION of the program runs before the string
    /// is used.
    pub fn text(&mut self, e: &'a Expression, later: bool) -> Text {
        let max = self.length_of(e.ty);
        let found = match &e.kind {
            ExpressionKind::Const(Value::Text(text)) => {
                let max = text.len().clamp(1, usize::from(MAX_TEXT)) as u8;
                let mut bytes = vec![0; usize::from(max) + 1];
                bytes[0] = text.len() as u8;
                bytes[1..=text.len()].copy_from_slice(text);
                let spot = Spot::at(self.constant(bytes, 1));
                return Text { spot, max };
            }
            ExpressionKind::Load(place) => {
                let spot = self.spot(place);
                Text { spot, max }
            }
            ExpressionKind::Convert(inner) => {
                // The instructions use at most `max` characters, so this cuts it off.
                let text = self.text(inner, later);
                let max = text.max.min(max);
                return Text { max, ..text };
            }
            // No other call changes a result.
            ExpressionKind::Call(call) => {
                return match self.call(call) {
                    Some(spot) => Text { spot, max },
                    None => self.no_text(),
                };
            }
            ExpressionKind::Standard {
                function: Function::Move,
                arguments,
                ..
            } => return self.text(&arguments[0], later),
            ExpressionKind::Standard {
                function: Function::Sel | Function::Mux,
                arguments,
                evaluate,
            } => return self.chosen(arguments, evaluate, max),
            _ => {
                let temp = self.hidden_text(self.bound(e));
                let mark = self.mark();
                self.make_text(e, Target::Hidden(temp));
                self.release(mark);
                return temp;
            }
        };
        if later {
            self.keep(found)
        } else {
            found
        }
    }

    fn no_text(&mut self) -> Text {
        self.broken();
        Text {
            spot: Spot::at(0),
            max: 1,
        }
    }

    /// `SEL` and `MUX`: all strings go to a hidden array, and the number is its index.
    fn chosen(&mut self, arguments: &'a [Expression], evaluate: &[u32], max: u8) -> Text {
        let is_sel = matches!(
            arguments.first().map(|a| self.elementary(a.ty)),
            Some(Some(Elementary::Bool))
        );
        let count = arguments.len() - 1;
        let stride = u32::from(max) + 1;
        let array = self.temp(Layout {
            size: u64::from(stride) * count as u64,
            align: 1,
            depth: 0,
        });
        let arguments = self.arguments(arguments, evaluate);
        self.push(array);
        if is_sel {
            self.argument(arguments[0]);
            self.code.op(Op::BToI);
        } else {
            self.code.push_int(0);
            self.argument(arguments[0]);
            self.code.push_int(count as i64 - 1);
            self.code.op(Op::LimitI { unsigned: false });
        }
        for (i, argument) in arguments[1..].iter().enumerate() {
            let mark = self.mark();
            let src = self.text_argument(*argument, false);
            self.push(array.plus(i as u32 * stride));
            self.code.op(Op::StrCopy { dst: max, src });
            self.release(mark);
        }
        self.code.index(IndexTable {
            low: 0,
            count: count as u32,
            stride,
        });
        // The address may have to wait below other values.
        let spot = Spot {
            location: super::places::Location::Stack(0),
            bit: None,
        };
        let spot = self.off_stack(spot, stride);
        Text { spot, max }
    }

    /// The most characters that a string can have.
    fn bound(&self, e: &Expression) -> u8 {
        let max = self.max_of(e.ty).unwrap_or(1);
        let ExpressionKind::Standard {
            function,
            arguments,
            ..
        } = &e.kind
        else {
            return match &e.kind {
                ExpressionKind::Convert(inner) => self.bound(inner).min(max),
                ExpressionKind::Const(Value::Text(text)) => text.len().clamp(1, 254) as u8,
                _ => max,
            };
        };
        let of = |i: usize| self.bound(&arguments[i]);
        match function {
            Function::Left | Function::Right | Function::Mid | Function::Delete => of(0),
            Function::Insert | Function::Replace => of(0).saturating_add(of(1)).min(max),
            Function::Concat => {
                let bounds = (0..arguments.len()).map(of);
                bounds.fold(0, u8::saturating_add).min(max)
            }
            _ => max,
        }
    }

    /// A string from a conversion or from one of the functions of chapter 9.8. The target is
    /// found after everything else is evaluated.
    fn make_text(&mut self, e: &'a Expression, target: Target<'a>) {
        let dst = target.max();
        let op = match &e.kind {
            ExpressionKind::ConvertTo(inner) => {
                self.value(inner);
                let unsigned = self.is_unsigned(inner.ty);
                match self.elementary(inner.ty) {
                    Some(Elementary::Bool) => Op::BToStr { dst },
                    Some(Elementary::Real) => Op::FToStr { dst },
                    Some(Elementary::Lreal) => Op::DToStr { dst },
                    _ => Op::IToStr { dst, unsigned },
                }
            }
            ExpressionKind::Standard {
                function: Function::Concat,
                arguments,
                evaluate,
            } => {
                let arguments = self.arguments(arguments, evaluate);
                return self.concat(&arguments, target);
            }
            ExpressionKind::Standard {
                function,
                arguments,
                evaluate,
            } => {
                let arguments = self.arguments(arguments, evaluate);
                let later: Vec<bool> = (1..=arguments.len())
                    .map(|i| arguments[i..].iter().any(|a| a.has_call()))
                    .collect();
                let src = self.text_argument(arguments[0], later[0]);
                let mut b = 0;
                let is_double = matches!(function, Function::Insert | Function::Replace);
                if is_double {
                    b = self.text_argument(arguments[1], later[1]);
                }
                for argument in &arguments[1 + usize::from(is_double)..] {
                    self.argument(*argument);
                }
                match function {
                    Function::Left => Op::StrLeft { dst, src },
                    Function::Right => Op::StrRight { dst, src },
                    Function::Mid => Op::StrMid { dst, src },
                    Function::Delete => Op::StrDelete { dst, src },
                    Function::Insert => Op::StrInsert { dst, a: src, b },
                    Function::Replace => Op::StrReplace { dst, a: src, b },
                    _ => return self.broken(),
                }
            }
            _ => return self.broken(),
        };
        self.push_target(target);
        self.code.op(op);
    }

    /// Joins the first two, then the result and the third, and so on.
    fn concat(&mut self, arguments: &[Argument<'a>], target: Target<'a>) {
        let mut a = self.text_argument(arguments[0], arguments[1].has_call());
        let last = arguments.len() - 1;
        if last > 1 {
            // No function changes this one while the next argument is evaluated.
            let part = self.hidden_text(MAX_TEXT);
            for argument in &arguments[1..last] {
                let b = self.text_argument(*argument, false);
                self.push(part.spot);
                let dst = part.max;
                self.code.op(Op::StrConcat { dst, a, b });
                self.push(part.spot);
                a = part.max;
            }
        }
        let b = self.text_argument(arguments[last], false);
        self.push_target(target);
        let dst = target.max();
        self.code.op(Op::StrConcat { dst, a, b });
    }

    fn push_target(&mut self, target: Target<'a>) {
        match target {
            Target::Hidden(text) => self.push(text.spot),
            Target::Place(place, _) => {
                let spot = self.spot(place);
                self.push(spot);
            }
        }
    }

    /// The place of a structure or array, as [`Emitter::text`].
    pub fn whole(&mut self, e: &'a Expression, later: bool) -> Spot {
        let spot = match &e.kind {
            ExpressionKind::Load(place) => self.spot(place),
            // No other call changes a result.
            ExpressionKind::Call(call) => {
                return self.call(call).unwrap_or_else(|| {
                    self.broken();
                    Spot::at(0)
                });
            }
            _ => {
                self.broken();
                return Spot::at(0);
            }
        };
        if !later {
            return spot;
        }
        self.push(spot);
        self.keep_whole(e.ty)
    }

    /// Copies the structure or array whose address is on the stack to a hidden temporary
    /// variable.
    fn keep_whole(&mut self, ty: TypeId) -> Spot {
        let temp = self.temp_for(ty);
        self.push(temp);
        self.copy(ty);
        temp
    }

    /// Copies a structure or array. Both addresses are on the stack.
    pub fn copy(&mut self, ty: TypeId) {
        let len = self.layouts.size(ty);
        self.code.op(Op::Copy { len });
    }

    /// `to := value;`. The right side goes first (R-6.9.3).
    pub fn assign(&mut self, to: &'a Place, value: &'a Expression) {
        if self.is_single(value.ty) {
            self.value(value);
            let spot = self.spot(to);
            return self.store(spot, value.ty);
        }
        let later = place_has_call(to);
        let Some(max) = self.max_of(value.ty) else {
            let from = self.whole(value, later);
            self.push(from);
            let spot = self.spot(to);
            self.push(spot);
            return self.copy(value.ty);
        };
        // A string that is made can go straight to its variable.
        let (mut made, mut least) = (value, max);
        while let ExpressionKind::Convert(inner) = &made.kind {
            made = inner;
            least = least.min(self.length_of(made.ty));
        }
        let is_made = match &made.kind {
            ExpressionKind::ConvertTo(_) => true,
            ExpressionKind::Standard { function, .. } => {
                !matches!(function, Function::Move | Function::Sel | Function::Mux)
            }
            _ => false,
        };
        if is_made && !later && least >= max.min(self.bound(made)) {
            return self.make_text(made, Target::Place(to, max));
        }
        let text = self.text(value, later);
        self.push(text.spot);
        let spot = self.spot(to);
        self.push(spot);
        self.code.op(Op::StrCopy {
            dst: max,
            src: text.max,
        });
    }

    /// A standard function whose result nobody uses. What can stop the program still does.
    pub fn evaluate(&mut self, e: &'a Expression) {
        if self.is_single(e.ty) {
            self.value(e);
            return self.code.op(Op::Drop);
        }
        let text = self.text(e, false);
        self.off_stack(text.spot, u32::from(text.max) + 1);
    }
}
