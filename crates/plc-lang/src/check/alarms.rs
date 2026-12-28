//! The properties of an `ALARM` (chapter 9.10). They stand in the start value of its variable, but
//! they are no values: they belong to the declaration.

use std::sync::LazyLock;

use plc_vm::alarms::{is_blank, is_text_char};
use plc_vm::memory::MAX_TEXT;
use plc_vm::{AlarmClass, Block};

use super::*;
use crate::ast::{Declaration, Part};
use crate::parser::parse;
use crate::stdlib::ALARM_CLASS;
use crate::types::Type;

/// Where [`Checker::declare_alarm_class`] puts it in [`Checker::type_infos`].
pub(super) const ALARM_CLASS_INDEX: usize = 0;

/// How to declare one, for the help of an error.
pub(super) const ALARM_EXAMPLE: &str =
    "write Fault : ALARM := (Text := 'What is wrong', Delay := T#1s);";

const PROPERTIES: [&str; 3] = ["Text", "Class", "NeedsAck"];

fn is_property(name: &str) -> bool {
    PROPERTIES.iter().any(|p| p.eq_ignore_ascii_case(name))
}

/// What the declaration says so far.
#[derive(Default)]
struct Properties {
    text: Option<String>,
    class: Option<AlarmClass>,
    needs_ack: Option<bool>,
}

impl<'a> Checker<'a, '_> {
    /// `AlarmClass` is there as if each project declared it, so it can do what every enumeration
    /// can. Nothing of it has an error.
    pub(super) fn declare_alarm_class(&mut self) {
        static SOURCE: LazyLock<Parsed> = LazyLock::new(|| parse(FileId(0), ALARM_CLASS));
        for part in &SOURCE.parts {
            let Part::Types(types) = part else {
                continue;
            };
            for declaration in types {
                let item = Item::Type(self.type_infos.len());
                self.names.insert(NoCase(&declaration.name.text), item);
                self.type_infos.push(TypeInfo {
                    file: FileId(0),
                    declaration,
                    ty: Lazy::NotYet,
                    depth: 0,
                    start: Lazy::NotYet,
                });
            }
        }
    }

    pub(super) fn is_alarm(&self, ty: TypeId) -> bool {
        matches!(self.types.get(ty), Type::StandardBlock(Block::Alarm))
    }

    /// The start value and the properties of a variable of type `ALARM`. `name` is its place.
    pub(super) fn alarm(
        &mut self,
        declaration: &'a Declaration,
        name: Span,
        ty: TypeId,
    ) -> Outcome<(Start, tree::Alarm)> {
        let members = match &declaration.start {
            None => &[][..],
            Some(start) => match &start.value {
                ast::Start::Members(members) => members,
                _ => {
                    // It has the wrong form, as for each instance.
                    let wrong = self.start_value(start, ty, &declaration.ty);
                    let why = "a start value of an alarm that isn't refused";
                    return Err(wrong.err().unwrap_or_else(|| self.bug(start.span, why)));
                }
            },
        };
        let mut seen: HashSet<NoCase<'a>> = HashSet::new();
        let mut properties = Properties::default();
        let mut inputs = Vec::new();
        let mut complete = Ok(());
        for (name, value) in members {
            let result = if !seen.insert(NoCase(&name.text)) {
                let message = format!("'{}' is given twice", name.text);
                Err(self.report(codes::BAD_START_VALUE, name.span, message))
            } else if is_property(&name.text) {
                self.property(name, value, &mut properties)
            } else {
                let input = self.start_member(name, value, ty);
                input.map(|input| inputs.push(input))
            };
            complete = result.and(complete);
        }
        if !seen.contains(&NoCase("Text")) {
            let message = "an ALARM needs a text that tells what is wrong";
            complete = Err(self.report(codes::BAD_PROPERTY, name, message));
            self.help("write := (Text := 'The valve did not open')");
        }
        complete?;
        let Some(text) = properties.text else {
            return Err(self.bug(name, "an alarm without its text"));
        };
        let start = match inputs.is_empty() {
            true => Start::Default,
            false => Start::Members(inputs.into()),
        };
        let class = properties.class.unwrap_or(AlarmClass::Error);
        let alarm = tree::Alarm {
            class,
            needs_ack: properties.needs_ack.unwrap_or(class == AlarmClass::Error),
            text,
        };
        Ok((start, alarm))
    }

    fn property(
        &mut self,
        name: &'a ast::Name,
        value: &'a Node<ast::Start>,
        properties: &mut Properties,
    ) -> Outcome<()> {
        let expression = match &value.value {
            ast::Start::Value(expression) => expression,
            ast::Start::Bad(reported) => return Err(*reported),
            ast::Start::List(_) | ast::Start::Members(_) => {
                let message = format!("{} has a single value", name.text);
                return Err(self.report(codes::BAD_START_VALUE, value.span, message));
            }
        };
        let is_it = |property: &str| name.text.eq_ignore_ascii_case(property);
        let ty = if is_it("Text") {
            self.types.text(MAX_TEXT)
        } else if is_it("Class") {
            self.type_by_index(ALARM_CLASS_INDEX, value.span)?
        } else {
            TypeId::BOOL
        };
        match self.single_start(expression, value.span, ty)? {
            Start::Value(Value::Text(text)) => {
                // A character of a string is one byte (R-1.6.2).
                let text: String = text.iter().map(|b| char::from(*b)).collect();
                if let Some(wrong) = text.chars().find(|c| !is_text_char(*c)) {
                    let message = format!(
                        "the text of an ALARM is one line without control characters; this has \
                         ${:02X}",
                        u32::from(wrong)
                    );
                    return Err(self.report(codes::BAD_PROPERTY, value.span, message));
                }
                if is_blank(&text) {
                    let message = "the text of an ALARM can't be empty";
                    return Err(self.report(codes::BAD_PROPERTY, value.span, message));
                }
                properties.text = Some(text);
            }
            Start::Value(Value::Bool(needs_ack)) => properties.needs_ack = Some(needs_ack),
            Start::Value(Value::Int(number)) => {
                let class = usize::try_from(number)
                    .ok()
                    .and_then(|i| AlarmClass::ALL.get(i));
                let Some(class) = class else {
                    return Err(self.bug(value.span, "an unknown class of alarms"));
                };
                properties.class = Some(*class);
            }
            _ => return Err(self.bug(value.span, "a property without a value")),
        }
        Ok(())
    }

    /// The error for a property where it can't stand: in a statement, a call, or the start value
    /// of a type. `None` when the name isn't one.
    pub(super) fn misplaced_property(
        &mut self,
        block: Block,
        name: &ast::Name,
    ) -> Option<Reported> {
        if block != Block::Alarm || !is_property(&name.text) {
            return None;
        }
        let message = format!(
            "{} is a property of the ALARM: it can only stand where the variable is declared",
            name.text
        );
        let reported = self.report(codes::BAD_PROPERTY, name.span, message);
        self.help("write Fault : ALARM := (Text := 'What is wrong', Class := AlarmClass#Warning);");
        Some(reported)
    }
}
