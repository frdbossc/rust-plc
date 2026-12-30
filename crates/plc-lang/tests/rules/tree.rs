//! Expressions as text with every bracket, to see what binds first.

use plc_lang::ast::{Expr, Literal, Node, Part, Start, Step, Stmt, VarBase, Variable};
use plc_lang::{parse, FileId};

/// The tree of an expression. It must have no errors.
pub fn tree(expression: &str) -> String {
    let text = format!("PROGRAM P\nx := {expression};\nEND_PROGRAM");
    let parsed = parse(FileId(0), &text);
    assert_eq!(parsed.problems, [], "{expression}");
    let [Part::Pou(pou)] = parsed.parts.as_slice() else {
        panic!("one PROGRAM");
    };
    let Stmt::Assign { value, .. } = &pou.body[0].value else {
        panic!("one assignment");
    };
    assert_eq!(&text[value.span.range()], expression);
    show(value)
}

fn show(node: &Node<Expr>) -> String {
    match &node.value {
        Expr::Literal(Literal::Integer(value)) => value.to_string(),
        Expr::Literal(Literal::Real(value)) => format!("{value:?}"),
        Expr::Literal(other) => format!("{other:?}"),
        Expr::Null => "NULL".to_string(),
        Expr::Address(address) => format!("{address:?}"),
        Expr::EnumValue(ty, name) => format!("{}#{}", ty.text, name.text),
        Expr::Variable(variable) => show_variable(variable),
        Expr::Unary(op, operand) => format!("{}({})", op.value.text(), show(operand)),
        Expr::Chain { first, rest } => rest.iter().fold(show(first), |left, (op, right)| {
            format!("({left} {} {})", op.value.text(), show(right))
        }),
        Expr::Brackets(inner) => show(inner),
        Expr::Call(call) => {
            let arguments = call.arguments.iter().map(|a| match &a.name {
                Some(name) if a.is_output => format!("{} => {}", name.text, show(&a.value)),
                Some(name) => format!("{} := {}", name.text, show(&a.value)),
                None => show(&a.value),
            });
            let arguments: Vec<_> = arguments.collect();
            format!("{}[{}]", show_variable(&call.target), arguments.join("; "))
        }
        Expr::Bad(_) => "bad".to_string(),
    }
}

fn show_variable(variable: &Variable) -> String {
    let mut text = match &variable.base {
        VarBase::Name(name) => name.text.to_string(),
        VarBase::This(_) => "THIS".to_string(),
        VarBase::Super(_) => "SUPER".to_string(),
    };
    for step in &variable.steps {
        text += &match &step.value {
            Step::Member(name) => format!(".{}", name.text),
            Step::Bit(bit) => format!(".{bit}"),
            Step::Index(indexes) => {
                let indexes: Vec<_> = indexes.iter().map(show).collect();
                format!("[{}]", indexes.join(","))
            }
            Step::Deref => "^".to_string(),
        };
    }
    text
}

/// A start value as text.
pub fn show_start(start: &Start) -> String {
    match start {
        Start::Value(value) => show(&Node {
            value: value.clone(),
            span: Default::default(),
        }),
        Start::List(items) => {
            let items = items.iter().map(|item| {
                let value = show_start(&item.value.value);
                match &item.count {
                    Some(count) => format!("{}({value})", show(count)),
                    None => value,
                }
            });
            format!("[{}]", items.collect::<Vec<_>>().join(", "))
        }
        Start::Members(members) => {
            let members = members
                .iter()
                .map(|(name, value)| format!("{} := {}", name.text, show_start(&value.value)));
            format!("({})", members.collect::<Vec<_>>().join(", "))
        }
        Start::Bad(_) => "bad".to_string(),
    }
}
