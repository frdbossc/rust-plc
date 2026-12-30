//! Calls of functions and instances (chapters 8 and 9).

use plc_vm::{Block, Elementary};

use super::expressions::Operand;
use super::places::Target;
use super::*;
use crate::ast::Expr;
use crate::consts::Number;
use crate::literal::range;
use crate::stdlib::{
    conversion_exists, conversion_sides, split_conversion, Allowed, ParameterType, ResultType,
    Side, Signature,
};
use crate::tree::{Argument, Call, Expression, ExpressionKind, Output, Place};
use crate::types::{as_real, common_of, is_bits, is_number, is_real, Type};

/// What stands in front of the brackets (R-8.1.1).
enum Callee {
    Instance(Place),
    Function(usize),
    Standard(&'static Signature),
    Conversion(Side, Side),
    /// `Mode_TO_INT`, with the type `Mode`.
    Enumeration(TypeId),
}

/// A call of a standard function whose common type isn't known yet.
#[derive(Clone, Debug)]
pub(super) struct OpenCall {
    signature: &'static Signature,
    /// The arguments that have the common type, with their position and place.
    commons: Vec<(usize, Operand, Span)>,
    /// The other ones.
    values: Vec<(usize, Expression)>,
    /// The positions in the order of the source.
    evaluate: Vec<u32>,
    span: Span,
}

impl OpenCall {
    pub fn name(&self) -> &'static str {
        self.signature.name
    }

    /// Whether the common type must be REAL or LREAL.
    pub fn is_real(&self) -> bool {
        let is_real = |operand: &Operand| match operand {
            Operand::Untyped(number) => matches!(number, Number::Real(_)),
            Operand::Open(call) => call.is_real(),
            Operand::Typed(_) | Operand::Bad(_) => false,
        };
        self.signature.allowed == Allowed::AsReal
            || self.commons.iter().any(|(_, operand, _)| is_real(operand))
    }

    /// Adds all numbers that get the common type.
    fn integers(&self, numbers: &mut Vec<i128>) {
        for (_, operand, _) in &self.commons {
            match operand {
                Operand::Untyped(Number::Int(value)) => numbers.push(*value),
                Operand::Open(call) => call.integers(numbers),
                _ => {}
            }
        }
    }
}

/// A parameter of a POU or standard block.
struct Parameter {
    position: usize,
    ty: TypeId,
    class: Class,
}

impl<'a> Checker<'a, '_> {
    /// A call as a statement.
    pub(super) fn call_statement(
        &mut self,
        call: &'a ast::Call,
        span: Span,
    ) -> Outcome<tree::StatementKind> {
        match self.callee(call)? {
            Callee::Instance(place) => {
                let (target, arguments, outputs) = self.instance_call(call, place)?;
                Ok(tree::StatementKind::Call(Call {
                    target,
                    arguments,
                    outputs,
                    span,
                }))
            }
            Callee::Function(pou) => {
                let call = self.function_call(call, pou, span)?;
                Ok(tree::StatementKind::Call(call))
            }
            other => {
                let operand = self.standard_value(call, other, span);
                self.defaulted(operand, span)
                    .map(tree::StatementKind::Evaluate)
            }
        }
    }

    /// A call in an expression.
    pub(super) fn call_value(&mut self, call: &'a ast::Call, span: Span) -> Operand {
        let callee = match self.callee(call) {
            Ok(callee) => callee,
            Err(reported) => return Operand::Bad(reported),
        };
        match callee {
            Callee::Instance(place) => {
                let name = self.types.name(place.ty);
                let message = format!("a call of an instance of {name} has no value");
                let reported = self.report(codes::TYPE_MISMATCH, span, message);
                self.help("call it as a statement of its own, and then read an output");
                self.mark_used(&place);
                Operand::Bad(reported)
            }
            Callee::Function(pou) => {
                let has_result = self.pous[pou].ast.result.is_some();
                let checked = self.function_call(call, pou, span);
                if !has_result {
                    let name = &self.pous[pou].ast.name.text;
                    let message = format!("'{name}' has no result, so it can't be used as a value");
                    return Operand::Bad(self.report(codes::TYPE_MISMATCH, span, message));
                }
                // The result is the first variable.
                let ty = self.variable_type(VarRef::Local(pou, 0), span);
                Operand::of(checked.and_then(|call| {
                    Ok(Expression {
                        ty: ty?,
                        kind: ExpressionKind::Call(Box::new(call)),
                        span,
                    })
                }))
            }
            other => self.standard_value(call, other, span),
        }
    }

    fn callee(&mut self, call: &'a ast::Call) -> Outcome<Callee> {
        let target = &call.target;
        let name = match &target.base {
            ast::VarBase::Name(name) => name,
            ast::VarBase::This(span) => {
                return Err(self.report(
                    codes::NOT_SUPPORTED,
                    *span,
                    "'THIS' is not supported yet",
                ));
            }
            ast::VarBase::Super(span) => {
                return Err(self.report(
                    codes::NOT_SUPPORTED,
                    *span,
                    "'SUPER' is not supported yet",
                ));
            }
        };
        let var = self.find_variable(&name.text)?;
        let ty = match var {
            Some(var) => Some(self.variable_type(var, name.span)?),
            None => None,
        };
        let is_block = |ty| matches!(self.types.get(ty), Type::Block(..) | Type::StandardBlock(_));
        // Something with members or an index can only be an instance.
        if ty.is_some_and(is_block) || !target.steps.is_empty() {
            if let Some(ty) = ty {
                self.no_method(call, ty)?;
            }
            let found = self.place(target)?;
            if matches!(
                self.types.get(found.place.ty),
                Type::Block(..) | Type::StandardBlock(_)
            ) {
                if found.read_only == Some(super::places::Reason::OtherProgram) {
                    let message = format!(
                        "only its own PROGRAM can call '{}'",
                        self.source_text(name.span)
                    );
                    return Err(self.report(codes::NO_SUCH_MEMBER, name.span, message));
                }
                return Ok(Callee::Instance(found.place));
            }
            let text = self.types.name(found.place.ty);
            let message = format!("{text} can't be called; only an instance or function can");
            let reported = self.report(codes::NOT_CALLABLE, name.span, message);
            if self.types.has_block(found.place.ty) {
                self.help(format!("call one element: {}[i](...)", name.text));
            }
            return Err(reported);
        }
        if let Some(Item::Pou(pou)) = self.item(&name.text)? {
            let (message, help) = match self.pous[pou].ast.kind {
                PouKind::Function => return Ok(Callee::Function(pou)),
                PouKind::Program => (
                    format!(
                        "the PROGRAM '{}' runs by itself and can't be called",
                        name.text
                    ),
                    "make it a FUNCTION_BLOCK to call it".to_string(),
                ),
                PouKind::FunctionBlock => (
                    format!(
                        "'{}' is a FUNCTION_BLOCK: only its instances can be called",
                        name.text
                    ),
                    format!("declare x : {}; and call x(...)", name.text),
                ),
            };
            let reported = self.report(codes::NOT_CALLABLE, name.span, message);
            self.help(help);
            return Err(reported);
        }
        if let Some(signature) = Signature::find(&name.text) {
            return Ok(Callee::Standard(signature));
        }
        if let Some((from, to)) = conversion_sides(&name.text) {
            if conversion_exists(from, to) {
                return Ok(Callee::Conversion(from, to));
            }
            let message = format!("there is no conversion {}", name.text.to_ascii_uppercase());
            let reported = self.report(codes::NOT_CALLABLE, name.span, message);
            self.missing_conversion_help(from, to);
            return Err(reported);
        }
        if let Some((from, to)) = split_conversion(&name.text) {
            if let Some(Item::Type(ty)) = self.item(from)? {
                let ty = self.type_by_index(ty, name.span)?;
                let is_enumeration = matches!(self.types.get(ty), Type::Enumeration(_));
                if is_enumeration && to.eq_ignore_ascii_case("INT") {
                    return Ok(Callee::Enumeration(ty));
                }
                if is_enumeration {
                    let message = format!("an enumeration only converts to INT: {from}_TO_INT");
                    return Err(self.report(codes::NOT_CALLABLE, name.span, message));
                }
            }
        }
        Err(self.not_callable(name, ty))
    }

    /// Reports `t.TON(...)` and `t.IN()`, which TIA has for its own blocks.
    fn no_method(&mut self, call: &'a ast::Call, ty: TypeId) -> Outcome<()> {
        let [first] = &call.target.steps[..] else {
            return Ok(());
        };
        let (ast::Step::Member(member), Type::StandardBlock(block)) =
            (&first.value, self.types.get(ty))
        else {
            return Ok(());
        };
        let block = *block;
        let name = call.target.base.name().map_or("", |n| &*n.text);
        let inputs: Vec<_> = self
            .parameter_names(None, Some(block), false)
            .iter()
            .map(|input| format!("{input} := ..."))
            .collect();
        let message = format!(
            "{} has nothing to call named '{}'",
            block.name(),
            member.text
        );
        let reported = self.report(codes::NOT_CALLABLE, member.span, message);
        self.help(format!("call it as {name}({})", inputs.join(", ")));
        for argument in &call.arguments {
            self.check_only(&argument.value);
        }
        Err(reported)
    }

    fn missing_conversion_help(&mut self, from: Side, to: Side) {
        let help = match (from, to) {
            _ if from == to => "both types are the same; leave the conversion out",
            (Side::Elementary(a), Side::Elementary(Elementary::Bool)) if is_real(a) => {
                "compare it, as in x <> 0.0"
            }
            (Side::Elementary(Elementary::Bool), Side::Elementary(b)) if is_real(b) => {
                "use SEL(x, 0.0, 1.0)"
            }
            (Side::Elementary(a), Side::Elementary(b)) if is_real(a) && is_bits(b) => {
                "TIA and TwinCAT give it different meanings; round with REAL_TO_DINT first"
            }
            (Side::Elementary(a), Side::Elementary(b)) if is_bits(a) && is_real(b) => {
                "convert it to an integer first, for example with WORD_TO_INT"
            }
            (Side::Elementary(a), Side::Text) if is_bits(a) => {
                "convert it to an integer first, for example with WORD_TO_UINT"
            }
            _ => return,
        };
        self.help(help);
    }

    /// `ty` is the type of the variable with this name, if there is one.
    fn not_callable(&mut self, name: &'a ast::Name, ty: Option<TypeId>) -> Reported {
        if let Some(block) = Block::from_name(&name.text) {
            let block = block.name();
            let message = format!("{block} is a block: only its instances can be called");
            let reported = self.report(codes::NOT_CALLABLE, name.span, message);
            self.help(format!("declare t : {block}; and call t(...)"));
            return reported;
        }
        if let (Some(reported), false) = (name.wrong, name.text.is_ascii()) {
            return reported;
        }
        if let Some(ty) = ty {
            let type_name = self.types.name(ty);
            let message = format!(
                "'{}' is a variable of type {type_name} and can't be called",
                name.text
            );
            let reported = self.report(codes::NOT_CALLABLE, name.span, message);
            if self.types.has_block(ty) {
                self.help(format!("call one element: {}[i](...)", name.text));
            }
            return reported;
        }
        let key = (self.pou, NoCase(&name.text));
        if let Some(reported) = self.undeclared.get(&key) {
            return *reported;
        }
        let message = format!("there is no function or instance '{}'", name.text);
        let reported = self.report(codes::NOT_CALLABLE, name.span, message);
        self.undeclared.insert(key, reported);
        let foreign = FOREIGN_FUNCTIONS
            .iter()
            .find(|(foreign, _)| foreign.eq_ignore_ascii_case(&name.text));
        if let Some((_, help)) = foreign {
            self.help(*help);
            return reported;
        }
        let mut functions: Vec<&'a str> = Vec::new();
        if self.suggestions > 0 {
            let all = self.pous.iter().map(|pou| pou.ast);
            let all = all.filter(|pou| pou.kind == PouKind::Function);
            functions.extend(all.map(|pou| &*pou.name.text));
            functions.extend(crate::stdlib::FUNCTIONS.iter().map(|f| f.name));
        }
        if let Some(like) = self.suggestion(&name.text, &functions) {
            self.help(format!("did you mean {like}?"));
        }
        reported
    }

    fn mark_used(&mut self, place: &Place) {
        let var = match place.base {
            tree::Base::Global(i) => VarRef::Global(i as usize),
            tree::Base::Local(i) => VarRef::Local(self.pou.unwrap_or(0), i as usize),
            tree::Base::Program(pou, i) => VarRef::Local(pou.0 as usize, i as usize),
            tree::Base::Io(_) => return,
        };
        let caller = self.pou.unwrap_or(0);
        let used_in = &mut self.variable_mut(var).used_in;
        if used_in.last() != Some(&caller) {
            used_in.push(caller);
        }
    }

    /// Remembers that this POU calls another one.
    fn calls(&mut self, callee: usize, span: Span) {
        if let Some(pou) = self.pou {
            if self.called.insert((pou, callee)) {
                self.pous[pou].calls.push((callee, span));
            }
        }
    }

    // POUs

    fn function_call(&mut self, call: &'a ast::Call, pou: usize, span: Span) -> Outcome<Call> {
        self.calls(pou, call.target.base.span());
        let (arguments, outputs) = self.arguments(call, Some(pou), None, true)?;
        Ok(Call {
            target: tree::Target::Function(PouId(pou as u32)),
            arguments,
            outputs,
            span,
        })
    }

    fn instance_call(
        &mut self,
        call: &'a ast::Call,
        place: Place,
    ) -> Outcome<(tree::Target, Vec<Argument>, Vec<Output>)> {
        self.mark_used(&place);
        match self.types.get(place.ty) {
            Type::Block(pou, _) => {
                let id = *pou;
                let pou = id.0 as usize;
                self.calls(pou, call.target.base.span());
                let (arguments, outputs) = self.arguments(call, Some(pou), None, false)?;
                Ok((tree::Target::Block(id, place), arguments, outputs))
            }
            Type::StandardBlock(block) => {
                let block = *block;
                let (arguments, outputs) = self.arguments(call, None, Some(block), false)?;
                Ok((tree::Target::Standard(block, place), arguments, outputs))
            }
            _ => Err(self.bug(call.target.base.span(), "a call of something else")),
        }
    }

    /// The parameter with this name.
    fn parameter(
        &mut self,
        pou: Option<usize>,
        block: Option<Block>,
        name: &ast::Name,
    ) -> Outcome<Option<Parameter>> {
        if let Some(block) = block {
            let members = block.members().iter().enumerate();
            let mut seen = members.filter(|(_, m)| !m.flags.hidden);
            let found = seen.find(|(_, m)| m.name.eq_ignore_ascii_case(&name.text));
            return Ok(found.map(|(position, member)| Parameter {
                position,
                ty: TypeId::of(member.ty),
                class: if member.flags.output {
                    Class::Output
                } else {
                    Class::Input
                },
            }));
        }
        let Some(pou) = pou else {
            return Ok(None);
        };
        let position = match self.pous[pou].names.get(&NoCase(&name.text)) {
            Some(Local::Variable(position)) => *position,
            Some(Local::Wrong(reported, _)) => return Err(*reported),
            Some(Local::External(_)) | None => return Ok(None),
        };
        let class = self.pous[pou].variables[position].class;
        let is_parameter = matches!(class, Class::Input | Class::Output | Class::InOut);
        Ok(is_parameter.then(|| self.parameter_at(pou, position, name.span)))
    }

    /// An error in its type makes that unknown.
    fn parameter_at(&mut self, pou: usize, position: usize, span: Span) -> Parameter {
        let var = VarRef::Local(pou, position);
        Parameter {
            position,
            ty: self
                .variable_type(var, span)
                .unwrap_or_else(TypeId::unknown),
            class: self.variable(var).class,
        }
    }

    /// Names of the parameters, for a message.
    fn parameter_names(
        &self,
        pou: Option<usize>,
        block: Option<Block>,
        outputs: bool,
    ) -> Vec<String> {
        if let Some(block) = block {
            let members = block.members().iter();
            let wanted = members.filter(|m| {
                if outputs {
                    m.flags.output
                } else {
                    m.flags.input
                }
            });
            return wanted.map(|m| m.name.to_string()).collect();
        }
        let Some(pou) = pou else {
            return Vec::new();
        };
        let variables = self.pous[pou].variables.iter();
        let wanted = variables.filter(|v| match v.class {
            Class::Output => outputs,
            Class::Input | Class::InOut => !outputs,
            _ => false,
        });
        wanted.map(|v| v.name.text.to_string()).collect()
    }

    /// Whether the call has names (R-8.1.4).
    fn has_names(&mut self, call: &'a ast::Call) -> Outcome<bool> {
        let named = call.arguments.iter().filter(|a| a.name.is_some()).count();
        let without = call.arguments.iter().find(|a| a.name.is_none());
        let (Some(first), true) = (without, named != 0) else {
            return Ok(named != 0);
        };
        let message = "write all parameters with their names, or none";
        let reported = self.report(codes::PARAMETER_NAMES, first.span, message);
        // What is in them can be wrong too.
        for argument in &call.arguments {
            self.check_only(&argument.value);
        }
        Err(reported)
    }

    /// The parameter in `IN = a`.
    fn compared_parameter(&self, node: &'a Node<Expr>, names: &[String]) -> Option<&'a str> {
        let Expr::Chain { first, rest } = &node.value else {
            return None;
        };
        let (Expr::Variable(variable), Some((op, _))) = (&first.value, rest.first()) else {
            return None;
        };
        let name = &variable.base.name()?.text;
        let is_parameter = names.iter().any(|other| other.eq_ignore_ascii_case(name));
        (op.value == ast::BinaryOp::Equal && is_parameter).then_some(name)
    }

    /// Looks for errors in an argument that has no parameter.
    pub(super) fn check_only(&mut self, node: &'a Node<Expr>) {
        match &node.value {
            Expr::Variable(_) => {
                self.target(node);
            }
            _ => {
                self.expression(node);
            }
        }
    }

    /// Arguments of a POU or standard block.
    fn arguments(
        &mut self,
        call: &'a ast::Call,
        pou: Option<usize>,
        block: Option<Block>,
        is_function: bool,
    ) -> Outcome<(Vec<Argument>, Vec<Output>)> {
        let callee = call.target.base.name().map_or("", |n| &*n.text);
        let named = self.has_names(call)?;
        if !named && !call.arguments.is_empty() && !is_function {
            // A block can have many, and there can be many calls.
            let names = match self.suggestions.checked_sub(1) {
                Some(left) => {
                    self.suggestions = left;
                    self.parameter_names(pou, block, false)
                }
                None => Vec::new(),
            };
            let message = "the parameters of an instance need their names";
            let reported = self.report(codes::PARAMETER_NAMES, call.arguments[0].span, message);
            if let Some(name) = self.compared_parameter(&call.arguments[0].value, &names) {
                // `t(IN = a)` is one mistake, and `IN` is no variable.
                self.help(format!("write {name} := ... to give a value; = compares"));
                return Err(reported);
            }
            if let Some(first) = names.first() {
                self.help(format!("write {callee}({first} := ...)"));
            }
            for argument in &call.arguments {
                self.check_only(&argument.value);
            }
            return Err(reported);
        }
        let mut arguments = Vec::with_capacity(call.arguments.len());
        let mut outputs = Vec::new();
        let mut seen = HashSet::new();
        let mut complete = Ok(());
        // A name that isn't there can be meant as one that is missing.
        let mut unknown = pou.and_then(|pou| self.pous[pou].wrong_parameters);
        if named {
            for argument in &call.arguments {
                let Some(name) = &argument.name else {
                    complete = Err(self.bug(argument.span, "a parameter without its name"));
                    continue;
                };
                let parameter = self.parameter(pou, block, name).and_then(|found| {
                    found.ok_or_else(|| self.unknown_parameter(callee, name, pou, block))
                });
                let parameter = match parameter {
                    Ok(parameter) => parameter,
                    Err(reported) => {
                        (complete, unknown) = (Err(reported), Some(reported));
                        self.check_only(&argument.value);
                        continue;
                    }
                };
                if !seen.insert(parameter.position) {
                    let message = format!("'{}' is given twice", name.text);
                    complete = Err(self.report(codes::TOO_MANY_PARAMETERS, name.span, message));
                }
                let is_output = parameter.class == Class::Output;
                if is_output != argument.is_output {
                    let message = if is_output {
                        format!("'{0}' is an output: write {0} => variable", name.text)
                    } else {
                        format!("'{0}' is not an output: write {0} := value", name.text)
                    };
                    complete = Err(self.report(codes::UNKNOWN_PARAMETER, name.span, message));
                    self.check_only(&argument.value);
                    continue;
                }
                if is_output {
                    match self.output(&argument.value, &parameter) {
                        Ok(output) => outputs.push(output),
                        Err(reported) => complete = Err(reported),
                    }
                } else {
                    match self.argument(&argument.value, &parameter, &name.text) {
                        Ok(argument) => arguments.push(argument),
                        Err(reported) => complete = Err(reported),
                    }
                }
            }
        } else if let Some(pou) = pou {
            self.positional(call, pou, &mut arguments, &mut seen)?;
        }
        if let Some(reported) = unknown {
            return Err(reported);
        }
        self.missing_in_outs(call, pou, &seen)?;
        complete.map(|()| (arguments, outputs))
    }

    /// Values without names fill the inputs and `VAR_IN_OUT` in their order (R-8.1.3).
    fn positional(
        &mut self,
        call: &'a ast::Call,
        pou: usize,
        arguments: &mut Vec<Argument>,
        seen: &mut HashSet<usize>,
    ) -> Outcome<()> {
        let (given, needed) = (call.arguments.len(), self.pous[pou].inputs.len());
        // `F()` gives nothing by name (R-8.1.3).
        if given == 0 {
            return Ok(());
        }
        if let Some(reported) = self.pous[pou].wrong_parameters {
            for argument in &call.arguments {
                self.check_only(&argument.value);
            }
            return Err(reported);
        }
        let mut complete = Ok(());
        for (i, argument) in call.arguments.iter().take(needed).enumerate() {
            let position = self.pous[pou].inputs[i];
            seen.insert(position);
            let name = self.pous[pou].variables[position].name;
            let parameter = self.parameter_at(pou, position, argument.span);
            match self.argument(&argument.value, &parameter, &name.text) {
                Ok(argument) => arguments.push(argument),
                Err(reported) => complete = Err(reported),
            }
        }
        if given == needed {
            return complete;
        }
        let callee = call.target.base.name().map_or("", |n| &*n.text);
        let name = |c: &Self, i: usize| {
            let position = c.pous[pou].inputs.get(i);
            position.map_or("", |i| &c.pous[pou].variables[*i].name.text)
        };
        if given < needed {
            let missing = name(self, given);
            let message = format!(
                "{callee} needs {needed} values without names, not {given}: '{missing}' is missing"
            );
            let reported = self.report(codes::MISSING_PARAMETER, call.close, message);
            let first = name(self, 0);
            self.help(format!(
                "with names, inputs can be left out: {callee}({first} := ...)"
            ));
            return Err(reported);
        }
        let message = format!("{callee} takes {needed} values, not {given}");
        let place = call.arguments[needed].span;
        let reported = self.report(codes::TOO_MANY_PARAMETERS, place, message);
        let mut outputs = self.pous[pou].variables.iter();
        if let Some(output) = outputs.find(|v| v.class == Class::Output) {
            let output = &output.name.text;
            self.help(format!("an output needs its name: {output} => variable"));
        }
        for argument in &call.arguments[needed..] {
            self.check_only(&argument.value);
        }
        Err(reported)
    }

    /// Every `VAR_IN_OUT` must be given (R-8.2.2).
    fn missing_in_outs(
        &mut self,
        call: &'a ast::Call,
        pou: Option<usize>,
        seen: &HashSet<usize>,
    ) -> Outcome<()> {
        let Some(pou) = pou.map(|pou| &self.pous[pou]) else {
            return Ok(());
        };
        let mut missing = pou.in_outs.iter().filter(|i| !seen.contains(i));
        let names: Vec<_> = missing
            .by_ref()
            .take(3)
            .map(|i| format!("'{}'", pou.variables[*i].name.text))
            .collect();
        if names.is_empty() {
            return Ok(());
        }
        let more = if missing.next().is_some() {
            " and others"
        } else {
            ""
        };
        let message = format!(
            "{} needs a variable for its VAR_IN_OUT {}{more}",
            call.target.base.name().map_or("", |n| &*n.text),
            names.join(", ")
        );
        Err(self.report(codes::MISSING_PARAMETER, call.close, message))
    }

    fn unknown_parameter(
        &mut self,
        callee: &str,
        name: &'a ast::Name,
        pou: Option<usize>,
        block: Option<Block>,
    ) -> Reported {
        if let Some(reported) = block.and_then(|block| self.misplaced_property(block, name)) {
            return reported;
        }
        let message = format!("{callee} has no parameter '{}'", name.text);
        let reported = self.report(codes::UNKNOWN_PARAMETER, name.span, message);
        if self.suggestions == 0 {
            return reported;
        }
        self.suggestions -= 1;
        let mut names = self.parameter_names(pou, block, false);
        names.extend(self.parameter_names(pou, block, true));
        if let Some(like) = similar(&name.text, names.iter().map(String::as_str)) {
            self.help(format!("did you mean {like}?"));
        } else if names.is_empty() {
            self.help("it has no parameters at all");
        } else if names.len() <= 10 {
            self.help(format!("it has {}", names.join(", ")));
        }
        reported
    }

    fn argument(
        &mut self,
        node: &'a Node<Expr>,
        parameter: &Parameter,
        name: &str,
    ) -> Outcome<Argument> {
        let variable = parameter.position as u32;
        if parameter.class == Class::InOut {
            let place = self.in_out(node, parameter.ty, name)?;
            return Ok(Argument::InOut { variable, place });
        }
        let operand = self.wanting(parameter.ty, |c| c.expression(node));
        let value = self.assigned(operand, parameter.ty, node.span)?;
        Ok(Argument::Input { variable, value })
    }

    /// The variable for a `VAR_IN_OUT` (R-8.2.3, R-8.2.4).
    fn in_out(&mut self, node: &'a Node<Expr>, ty: TypeId, name: &str) -> Outcome<Place> {
        let found = match self.target(node) {
            Target::Found(found) => found,
            Target::Bad(reported) => return Err(reported),
            Target::NoPlace => {
                let message = format!("'{name}' is a VAR_IN_OUT and needs a variable, not a value");
                return Err(self.report(codes::BAD_IN_OUT, node.span, message));
            }
        };
        if self.types.has_block(found.place.ty) {
            self.mark_used(&found.place);
        }
        if found.is_loop_variable {
            self.check_writable(&found, node.span)?;
        }
        if found.is_bit {
            let message = format!("'{name}' is a VAR_IN_OUT and can't take a single bit");
            let reported = self.report(codes::BAD_IN_OUT, node.span, message);
            self.help("use a BOOL variable, and copy it before and after the call");
            return Err(reported);
        }
        if let Some(reason) = found.read_only {
            let text = self.reason_text(reason, self.source_text(node.span));
            let message =
                format!("'{name}' is a VAR_IN_OUT and may change its variable, but {text}");
            return Err(self.report(codes::BAD_IN_OUT, node.span, message));
        }
        let ty = ty.known()?;
        if found.place.ty != ty {
            let (its, needed) = (self.types.name(found.place.ty), self.types.name(ty));
            let message =
                format!("'{name}' is a VAR_IN_OUT of type {needed}; {its} is another type");
            return Err(self.report(codes::BAD_IN_OUT, node.span, message));
        }
        Ok(found.place)
    }

    /// `Q => variable` (R-8.1.6).
    fn output(&mut self, node: &'a Node<Expr>, parameter: &Parameter) -> Outcome<Output> {
        let found = match self.target(node) {
            Target::Found(found) => found,
            Target::Bad(reported) => return Err(reported),
            Target::NoPlace => {
                let message = "a variable must follow =>, not a value";
                return Err(self.report(codes::NOT_WRITABLE, node.span, message));
            }
        };
        self.check_writable(&found, node.span)?;
        parameter.ty.known()?;
        let to = Self::place_type(&found.place);
        if !self.types.converts(parameter.ty, to) || self.types.has_block(to) {
            let (from, name) = (self.types.name(parameter.ty), self.types.name(to));
            let message =
                format!("this output is {from}, which doesn't convert to {name} by itself");
            let reported = self.report(codes::TYPE_MISMATCH, node.span, message);
            self.help("read the output after the call, and convert it there");
            return Err(reported);
        }
        Ok(Output {
            variable: parameter.position as u32,
            ty: parameter.ty,
            to: found.place,
        })
    }

    // The standard library

    fn standard_value(&mut self, call: &'a ast::Call, callee: Callee, span: Span) -> Operand {
        match callee {
            Callee::Standard(signature) => self.standard_function(call, signature, span),
            Callee::Conversion(from, to) => {
                let from = match from {
                    Side::Elementary(ty) => Some(TypeId::of(ty)),
                    Side::Text => None,
                };
                let to = match to {
                    Side::Elementary(ty) => TypeId::of(ty),
                    // No number or BOOL gives a longer text (R-5.2.3).
                    Side::Text => self.types.text(24),
                };
                self.conversion_call(call, from, to, span)
            }
            Callee::Enumeration(ty) => self.conversion_call(call, Some(ty), TypeId::INT, span),
            Callee::Instance(_) | Callee::Function(_) => {
                Operand::Bad(self.bug(span, "a call of the standard library that is none"))
            }
        }
    }

    /// `from` is `None` for a string of any length.
    fn conversion_call(
        &mut self,
        call: &'a ast::Call,
        from: Option<TypeId>,
        to: TypeId,
        span: Span,
    ) -> Operand {
        let values = self.standard_arguments(call, 1, 1, &|_| "IN".to_string());
        let node = values.and_then(|values| match values.first() {
            Some((_, node)) => Ok(*node),
            None => Err(self.bug(span, "a conversion of nothing")),
        });
        let value = node.and_then(|node| {
            let operand = self.expression(node);
            match from {
                Some(from) => self.assigned(operand, from, node.span),
                None => self.text(operand, node.span),
            }
        });
        Operand::of(value.map(|value| Expression {
            ty: to,
            kind: ExpressionKind::ConvertTo(Box::new(value)),
            span,
        }))
    }

    /// A string of any length.
    fn text(&mut self, operand: Operand, span: Span) -> Outcome<Expression> {
        let name = match operand {
            Operand::Bad(reported) => return Err(reported),
            Operand::Typed(value) if matches!(self.types.get(value.ty), Type::Text(_)) => {
                return Ok(value);
            }
            ref other => self.operand_name(other),
        };
        let message = format!("expected a STRING, got {name}");
        let reported = self.report(codes::TYPE_MISMATCH, span, message);
        if let Operand::Typed(value) = &operand {
            let ty = self.types.text(24);
            self.conversion_help(value.ty, ty);
        }
        Err(reported)
    }

    /// The arguments with the position of their parameter, in the order of the source. All
    /// parameters up to `least` must be there.
    fn standard_arguments(
        &mut self,
        call: &'a ast::Call,
        least: usize,
        most: usize,
        name_of: &dyn Fn(usize) -> String,
    ) -> Outcome<Vec<(usize, &'a Node<Expr>)>> {
        let callee = call.target.base.name().map_or("", |n| &*n.text);
        let named = self.has_names(call)?;
        let given = call.arguments.len();
        let mut result: Vec<(usize, &'a Node<Expr>)> = Vec::with_capacity(given.min(most));
        let mut complete = Ok(());
        for (i, argument) in call.arguments.iter().enumerate() {
            let position = match &argument.name {
                None => i,
                Some(name) => {
                    let mut positions = 0..most;
                    let found = positions.find(|i| name_of(*i).eq_ignore_ascii_case(&name.text));
                    match found {
                        Some(position) if !argument.is_output => position,
                        Some(_) => {
                            let message =
                                format!("'{0}' is an input: write {0} := value", name.text);
                            complete =
                                Err(self.report(codes::UNKNOWN_PARAMETER, name.span, message));
                            continue;
                        }
                        None => {
                            let message = format!("{callee} has no parameter '{}'", name.text);
                            complete =
                                Err(self.report(codes::UNKNOWN_PARAMETER, name.span, message));
                            let names: Vec<_> = (0..most.min(4)).map(name_of).collect();
                            self.help(if names.is_empty() {
                                "it has no parameters at all".to_string()
                            } else {
                                format!("it has {}", names.join(", "))
                            });
                            continue;
                        }
                    }
                }
            };
            if position >= most {
                let message = format!("{callee} takes at most {most} values, not {given}");
                complete = Err(self.report(codes::TOO_MANY_PARAMETERS, argument.span, message));
                break;
            }
            if result.iter().any(|(other, _)| *other == position) {
                let message = format!("'{}' is given twice", name_of(position));
                complete = Err(self.report(codes::TOO_MANY_PARAMETERS, argument.span, message));
                continue;
            }
            result.push((position, &argument.value));
        }
        complete?;
        // With names, `IN3` can't be left out when `IN4` is there.
        let highest = result.iter().map(|(position, _)| position + 1).max();
        let needed = highest.unwrap_or(0).max(least);
        let missing = (0..needed).find(|i| !result.iter().any(|(position, _)| position == i));
        if let Some(missing) = missing {
            let message = if named || least == 1 {
                format!("{callee} needs a value for '{}'", name_of(missing))
            } else {
                let names: Vec<_> = (0..least).map(name_of).collect();
                format!("{callee} needs {} values: {}", least, names.join(", "))
            };
            return Err(self.report(codes::MISSING_PARAMETER, call.close, message));
        }
        Ok(result)
    }

    fn standard_function(
        &mut self,
        call: &'a ast::Call,
        signature: &'static Signature,
        span: Span,
    ) -> Operand {
        let least = signature.parameters.len();
        let name_of = |position| signature.parameter_name(position);
        let given = match self.standard_arguments(call, least, signature.most(), &name_of) {
            Ok(given) => given,
            Err(reported) => return Operand::Bad(reported),
        };
        // First every value by itself, in the order of the source.
        let mut open = OpenCall {
            signature,
            commons: Vec::new(),
            values: Vec::new(),
            evaluate: given.iter().map(|(position, _)| *position as u32).collect(),
            span,
        };
        let mut complete = Ok(());
        for (position, node) in &given {
            let operand = self.expression(node);
            let Some(parameter) = signature.parameter(*position) else {
                return Operand::Bad(self.bug(node.span, "a parameter that isn't there"));
            };
            let value = match parameter.ty {
                ParameterType::Common => {
                    if let Operand::Bad(reported) = operand {
                        complete = Err(reported);
                    }
                    open.commons.push((*position, operand, node.span));
                    continue;
                }
                ParameterType::Bool => self.assigned(operand, TypeId::BOOL, node.span),
                ParameterType::Dint => self.assigned(operand, TypeId::DINT, node.span),
                ParameterType::Text => self.text(operand, node.span),
            };
            match value {
                Ok(value) => open.values.push((*position, value)),
                Err(reported) => complete = Err(reported),
            }
        }
        if let Err(reported) = complete {
            return Operand::Bad(reported);
        }
        let closed = if signature.allowed == Allowed::Nothing {
            // No common type, so it doesn't matter.
            Ok(self.finished(open, TypeId::DINT))
        } else {
            let typed = open.commons.iter();
            if typed
                .clone()
                .any(|(_, o, _)| matches!(o, Operand::Typed(_)))
            {
                self.common_type(&open).and_then(|ty| self.close(open, ty))
            } else if signature.allowed == Allowed::OnlyBits {
                let message = format!(
                    "{} needs a bit string; a number alone has no number of bits",
                    signature.name
                );
                let reported = self.report(codes::TYPE_MISMATCH, given[0].1.span, message);
                self.help("give it a type, such as WORD#1");
                Err(reported)
            } else if signature.result == ResultType::Common {
                return Operand::Open(Box::new(open));
            } else {
                self.close_alone(open)
            }
        };
        Operand::of(closed)
    }

    /// The common type of the arguments that have one (R-9.5.8), or the real type in which
    /// they are calculated.
    fn common_type(&mut self, call: &OpenCall) -> Outcome<TypeId> {
        let name = call.name();
        let mut all: Vec<TypeId> = Vec::new();
        let mut joined: Result<TypeId, Span> = Err(call.span);
        for (_, operand, place) in &call.commons {
            if let Operand::Typed(value) = operand {
                all.push(value.ty);
                joined = self.common_of(&all).ok_or(*place);
            }
        }
        let ty = match joined {
            Ok(ty) => ty,
            Err(place) => {
                all.dedup();
                let names: Vec<_> = all.iter().map(|ty| self.types.name(*ty)).collect();
                let message = format!(
                    "{name} can't join {}: no type holds all of them",
                    names.join(" and ")
                );
                return Err(self.report(codes::TYPE_MISMATCH, place, message));
            }
        };
        let first = call
            .commons
            .first()
            .map_or(call.span, |(_, _, place)| *place);
        self.check_allowed(call.signature, ty, first)?;
        // An untyped real makes an integer type a real one, and some functions always do.
        match self.types.elementary(ty) {
            Some(e) if is_number(e) && call.is_real() => {
                let Some(real) = as_real(e) else {
                    let number = e.name();
                    let message = format!(
                        "{name} calculates in REAL or LREAL, and {number} doesn't fit in either"
                    );
                    let reported = self.report(codes::TYPE_MISMATCH, first, message);
                    self.help(format!("convert it: {number}_TO_LREAL"));
                    return Err(reported);
                };
                Ok(TypeId::of(real))
            }
            _ => Ok(ty),
        }
    }

    /// The call with this common type. Every number without a type must fit it.
    pub(super) fn close(&mut self, mut call: OpenCall, ty: TypeId) -> Outcome<Expression> {
        let first = call
            .commons
            .first()
            .map_or(call.span, |(_, _, place)| *place);
        self.check_allowed(call.signature, ty, first)?;
        for (position, operand, place) in std::mem::take(&mut call.commons) {
            let value = self.assigned(operand, ty, place)?;
            call.values.push((position, value));
        }
        Ok(self.finished(call, ty))
    }

    /// A call with only untyped arguments, at a place that doesn't need a type (R-6.2.11).
    pub(super) fn close_alone(&mut self, call: OpenCall) -> Outcome<Expression> {
        if call.is_real() {
            return self.close(call, TypeId::LREAL);
        }
        let mut numbers = Vec::new();
        call.integers(&mut numbers);
        let low = numbers.iter().min().copied().unwrap_or(0);
        let high = numbers.iter().max().copied().unwrap_or(0);
        let holds = |ty: &Elementary| {
            range(*ty).is_some_and(|(lowest, highest)| lowest <= low && high <= highest)
        };
        let mut types = [Elementary::Dint, Elementary::Lint, Elementary::Ulint].into_iter();
        let Some(ty) = types.find(holds) else {
            let message = format!("no type holds both {low} and {high}");
            return Err(self.report(codes::TYPE_MISMATCH, call.span, message));
        };
        self.close(call, TypeId::of(ty))
    }

    /// `ty` is the common type.
    fn finished(&mut self, mut call: OpenCall, ty: TypeId) -> Expression {
        call.values.sort_by_key(|(position, _)| *position);
        let ty = match call.signature.result {
            ResultType::Common => ty,
            ResultType::Dint => TypeId::DINT,
            ResultType::Int => TypeId::INT,
            ResultType::Time => TypeId::TIME,
            ResultType::Text => self.types.text(254),
        };
        Expression {
            ty,
            kind: ExpressionKind::Standard {
                function: call.signature.function,
                arguments: call.values.into_iter().map(|(_, value)| value).collect(),
                evaluate: call.evaluate,
            },
            span: call.span,
        }
    }

    /// The type to which all of them convert (R-9.5.8). The order doesn't matter.
    fn common_of(&mut self, all: &[TypeId]) -> Option<TypeId> {
        let first = *all.first()?;
        if all.iter().all(|ty| *ty == first) {
            return Some(first);
        }
        if let Type::Text(_) = self.types.get(first) {
            let lengths = all.iter().map(|ty| match self.types.get(*ty) {
                Type::Text(max) => Some(*max),
                _ => None,
            });
            let longest = lengths.collect::<Option<Vec<_>>>()?.into_iter().max()?;
            return Some(self.types.text(longest));
        }
        let elementary = all.iter().map(|ty| self.types.elementary(*ty));
        common_of(&elementary.collect::<Option<Vec<_>>>()?).map(TypeId::of)
    }

    fn check_allowed(&mut self, signature: &Signature, ty: TypeId, span: Span) -> Outcome<()> {
        let elementary = self.types.elementary(ty);
        let is_time = elementary == Some(Elementary::Time);
        let number = elementary.is_some_and(is_number);
        let (fits, needs) = match signature.allowed {
            Allowed::Nothing => (true, ""),
            Allowed::Numbers | Allowed::AsReal => (number, "a number"),
            Allowed::NumbersAndTime => (number || is_time, "a number or a TIME"),
            Allowed::OnlyReal => (elementary.is_some_and(is_real), "a REAL or LREAL"),
            Allowed::OnlyBits => (
                elementary.is_some_and(is_bits),
                "a BYTE, WORD, DWORD or LWORD",
            ),
            Allowed::Single => (
                matches!(
                    self.types.get(ty),
                    Type::Elementary(_) | Type::Text(_) | Type::Enumeration(_)
                ),
                "single values, not structures or arrays",
            ),
        };
        if fits {
            return Ok(());
        }
        let message = format!(
            "{} needs {needs}, got {}",
            signature.name,
            self.types.name(ty)
        );
        Err(self.report(codes::TYPE_MISMATCH, span, message))
    }
}

/// Functions that people bring from TIA and TwinCAT.
const FOREIGN_FUNCTIONS: &[(&str, &str)] = &[
    ("ROUND", "use REAL_TO_DINT, which rounds to the nearest"),
    ("CEIL", "it isn't there; use REAL_TO_DINT or TRUNC"),
    ("FLOOR", "it isn't there; use REAL_TO_DINT or TRUNC"),
    ("SQR", "write x * x"),
    ("SWAP", "use SHL and SHR"),
    ("TIME_TCK", "use TIME()"),
    ("RUNTIME", "use TIME()"),
    (
        "CONVERT",
        "use a conversion with two types, such as INT_TO_REAL",
    ),
    ("VAL_STRG", "use a conversion such as INT_TO_STRING"),
    ("STRG_VAL", "use a conversion such as STRING_TO_INT"),
    (
        "SIZEOF",
        "it isn't there: sizes are known in the declaration",
    ),
    ("ADR", "there are no pointers; use VAR_IN_OUT"),
    ("MEMCPY", "assign the whole structure or array"),
    ("MOVE_BLK", "assign the whole array, or use FOR"),
];
