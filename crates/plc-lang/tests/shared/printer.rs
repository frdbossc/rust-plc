//! Writes the syntax tree back as tokens. Every token of the source must be in the tree, at its
//! place, or the parser has lost something or turned it round.

use plc_lang::ast::*;
use plc_lang::lexer::{tokenize, Sym, TokenKind};
use plc_lang::{parse, FileId, Span};

struct Printer<'t> {
    text: &'t str,
    words: Vec<String>,
}

/// The tokens that count: not blanks and comments, and not `;`, because some of them are free.
fn words(text: &str) -> Vec<String> {
    let tokens = tokenize(FileId(0), text).tokens;
    let counts = |kind| kind != TokenKind::End && kind != TokenKind::Symbol(Sym::Semicolon);
    let words = tokens
        .iter()
        .filter(|t| !t.kind.is_blank() && counts(t.kind));
    words
        .map(|t| text[t.span().range()].to_uppercase())
        .collect()
}

impl Printer<'_> {
    fn word(&mut self, word: &str) {
        self.words.push(word.to_uppercase());
    }

    /// Literals and addresses are taken from the source.
    fn source(&mut self, span: Span) {
        self.words.extend(words(&self.text[span.range()]));
    }

    /// The items with `,` between them.
    fn list<T>(&mut self, items: &[T], mut each: impl FnMut(&mut Self, &T)) {
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                self.word(",");
            }
            each(self, item);
        }
    }

    fn section(&mut self, section: &Section) {
        self.word(section.kind.text());
        // Both together are refused later, in any order.
        let mut words = [(section.constant, "CONSTANT"), (section.retain, "RETAIN")];
        words.sort_by_key(|(span, _)| span.map(|span| span.start));
        for (_, word) in words.iter().filter(|(span, _)| span.is_some()) {
            self.word(word);
        }
        for declaration in &section.declarations {
            self.declaration(declaration);
        }
        self.word("END_VAR");
    }

    fn declaration(&mut self, declaration: &Declaration) {
        self.list(&declaration.names, |p, name| p.word(&name.text));
        if let Some(at) = &declaration.at {
            self.word("AT");
            self.source(at.span);
        }
        self.word(":");
        self.ty(&declaration.ty);
        self.start_after(&declaration.start);
    }

    fn ty(&mut self, ty: &Node<TypeExpr>) {
        match &ty.value {
            TypeExpr::Elementary(ty) => self.word(ty.name()),
            TypeExpr::Text(length) => {
                self.word("STRING");
                if let Some(length) = length {
                    self.word("[");
                    self.expression(length);
                    self.word("]");
                }
            }
            TypeExpr::Array { bounds, element } => {
                self.word("ARRAY");
                self.word("[");
                self.list(bounds, |p, (low, high)| {
                    p.expression(low);
                    p.word("..");
                    p.expression(high);
                });
                self.word("]");
                self.word("OF");
                self.ty(element);
            }
            TypeExpr::Name(name) => self.word(&name.text),
            TypeExpr::Bad(_) => self.word("a bad type"),
        }
    }

    fn start_after(&mut self, start: &Option<Node<Start>>) {
        if let Some(start) = start {
            self.word(":=");
            self.start(start);
        }
    }

    fn start(&mut self, start: &Node<Start>) {
        match &start.value {
            Start::Value(value) => self.value(value, start.span),
            Start::List(items) => {
                self.word("[");
                self.list(items, |p, item| match &item.count {
                    Some(count) => {
                        p.expression(count);
                        p.word("(");
                        p.start(&item.value);
                        p.word(")");
                    }
                    None => p.start(&item.value),
                });
                self.word("]");
            }
            Start::Members(members) => {
                self.word("(");
                self.list(members, |p, (name, value)| {
                    p.word(&name.text);
                    p.word(":=");
                    p.start(value);
                });
                self.word(")");
            }
            Start::Bad(_) => self.word("a bad start value"),
        }
    }

    fn expression(&mut self, node: &Node<Expr>) {
        self.value(&node.value, node.span);
    }

    fn value(&mut self, value: &Expr, span: Span) {
        match value {
            Expr::Literal(_) | Expr::Address(_) => self.source(span),
            Expr::Null => self.word("NULL"),
            Expr::EnumValue(ty, name) => {
                self.word(&ty.text);
                self.word("#");
                self.word(&name.text);
            }
            Expr::Variable(variable) => self.variable(variable),
            Expr::Unary(op, inner) => {
                self.word(op.value.text());
                self.expression(inner);
            }
            Expr::Chain { first, rest } => {
                self.expression(first);
                for (op, right) in rest {
                    // `&` is another way to write `AND`.
                    match &self.text[op.span.range()] {
                        "&" if op.value.text() == "AND" => self.word("&"),
                        _ => self.word(op.value.text()),
                    }
                    self.expression(right);
                }
            }
            Expr::Brackets(inner) => {
                self.word("(");
                self.expression(inner);
                self.word(")");
            }
            Expr::Call(call) => self.call(call),
            Expr::Bad(_) => self.word("a bad expression"),
        }
    }

    fn variable(&mut self, variable: &Variable) {
        match &variable.base {
            VarBase::Name(name) => self.word(&name.text),
            VarBase::This(_) => self.word("THIS"),
            VarBase::Super(_) => self.word("SUPER"),
        }
        for step in &variable.steps {
            match &step.value {
                Step::Member(name) => {
                    self.word(".");
                    self.word(&name.text);
                }
                Step::Bit(_) => self.source(step.span),
                Step::Index(indexes) => {
                    self.word("[");
                    self.list(indexes, |p, index| p.expression(index));
                    self.word("]");
                }
                Step::Deref => self.word("^"),
            }
        }
    }

    fn call(&mut self, call: &Call) {
        self.variable(&call.target);
        self.word("(");
        self.list(&call.arguments, |p, argument| {
            if let Some(name) = &argument.name {
                p.word(&name.text);
                p.word(if argument.is_output { "=>" } else { ":=" });
            }
            p.expression(&argument.value);
        });
        self.word(")");
    }

    fn body(&mut self, statements: &[Node<Stmt>]) {
        statements.iter().for_each(|s| self.statement(&s.value));
    }

    fn otherwise(&mut self, body: &Option<Vec<Node<Stmt>>>) {
        if let Some(body) = body {
            self.word("ELSE");
            self.body(body);
        }
    }

    fn statement(&mut self, statement: &Stmt) {
        match statement {
            Stmt::Assign { target, value } => {
                self.expression(target);
                self.word(":=");
                self.expression(value);
            }
            Stmt::Cast { target, value } => {
                self.expression(target);
                self.word("?=");
                self.expression(value);
            }
            Stmt::Call(call) => self.call(call),
            Stmt::If {
                branches,
                otherwise,
            } => {
                for (i, (condition, body)) in branches.iter().enumerate() {
                    self.word(if i == 0 { "IF" } else { "ELSIF" });
                    self.expression(condition);
                    self.word("THEN");
                    self.body(body);
                }
                self.otherwise(otherwise);
                self.word("END_IF");
            }
            Stmt::Case {
                selector,
                branches,
                otherwise,
            } => {
                self.word("CASE");
                self.expression(selector);
                self.word("OF");
                for branch in branches {
                    self.list(&branch.labels, |p, label| {
                        p.expression(&label.low);
                        if let Some(high) = &label.high {
                            p.word("..");
                            p.expression(high);
                        }
                    });
                    self.word(":");
                    self.body(&branch.body);
                }
                self.otherwise(otherwise);
                self.word("END_CASE");
            }
            Stmt::For {
                variable,
                from,
                to,
                by,
                body,
            } => {
                for (word, part) in [("FOR", variable), (":=", from), ("TO", to)] {
                    self.word(word);
                    self.expression(part);
                }
                if let Some(by) = by {
                    self.word("BY");
                    self.expression(by);
                }
                self.word("DO");
                self.body(body);
                self.word("END_FOR");
            }
            Stmt::While { condition, body } => {
                self.word("WHILE");
                self.expression(condition);
                self.word("DO");
                self.body(body);
                self.word("END_WHILE");
            }
            Stmt::Repeat { body, until } => {
                self.word("REPEAT");
                self.body(body);
                self.word("UNTIL");
                self.expression(until);
                self.word("END_REPEAT");
            }
            Stmt::Exit => self.word("EXIT"),
            Stmt::Continue => self.word("CONTINUE"),
            Stmt::Return => self.word("RETURN"),
            Stmt::Empty => {}
            Stmt::Bad(_) => self.word("a bad statement"),
        }
    }

    fn type_declaration(&mut self, declaration: &TypeDecl) {
        self.word(&declaration.name.text);
        self.word(":");
        match &declaration.body {
            TypeBody::Alias { ty, start } => {
                self.ty(ty);
                self.start_after(start);
            }
            TypeBody::Enumeration { values, start } => {
                self.word("(");
                self.list(values, |p, value| {
                    p.word(&value.name.text);
                    if let Some(number) = &value.number {
                        p.word(":=");
                        p.expression(number);
                    }
                });
                self.word(")");
                if let Some(start) = start {
                    self.word(":=");
                    self.word(&start.text);
                }
            }
            TypeBody::Structure { members } => {
                self.word("STRUCT");
                members.iter().for_each(|m| self.declaration(m));
                self.word("END_STRUCT");
            }
            TypeBody::Bad(_) => self.word("a bad type"),
        }
    }

    fn members(&mut self, methods: &[Method], properties: &[Property]) {
        enum MemberRef<'m> {
            Method(&'m Method),
            Property(&'m Property),
        }
        let mut all: Vec<MemberRef<'_>> = methods
            .iter()
            .map(MemberRef::Method)
            .chain(properties.iter().map(MemberRef::Property))
            .collect();
        all.sort_by_key(|m| match m {
            MemberRef::Method(m) => m.span.start,
            MemberRef::Property(p) => p.span.start,
        });
        for member in all {
            match member {
                MemberRef::Method(method) => self.method(method),
                MemberRef::Property(prop) => self.property(prop),
            }
        }
    }

    fn method(&mut self, method: &Method) {
        self.word("METHOD");
        for modifier in &method.modifiers {
            self.word(modifier.value.text());
        }
        self.word(&method.name.text);
        if let Some(result) = &method.result {
            self.word(":");
            self.ty(result);
        }
        method.sections.iter().for_each(|s| self.section(s));
        self.body(&method.body);
        self.word("END_METHOD");
    }

    fn property(&mut self, prop: &Property) {
        self.word("PROPERTY");
        for modifier in &prop.modifiers {
            self.word(modifier.value.text());
        }
        self.word(&prop.name.text);
        self.word(":");
        self.ty(&prop.ty);
        for acc in &prop.accessors {
            self.word(acc.kind.text());
            for modifier in &acc.modifiers {
                self.word(modifier.value.text());
            }
            acc.sections.iter().for_each(|s| self.section(s));
            self.body(&acc.body);
            self.word(acc.kind.end_text());
        }
        self.word("END_PROPERTY");
    }

    fn part(&mut self, part: &Part) {
        match part {
            Part::Section(section) => self.section(section),
            Part::Types(types) => {
                self.word("TYPE");
                types.iter().for_each(|ty| self.type_declaration(ty));
                self.word("END_TYPE");
            }
            Part::Interface(iface) => {
                self.word("INTERFACE");
                self.word(&iface.name.text);
                if !iface.extends.is_empty() {
                    self.word("EXTENDS");
                    self.list(&iface.extends, |p, name| p.word(&name.text));
                }
                self.members(&iface.methods, &iface.properties);
                self.word("END_INTERFACE");
            }
            Part::Pou(pou) => {
                self.word(pou.kind.text());
                for modifier in &pou.modifiers {
                    self.word(modifier.value.text());
                }
                self.word(&pou.name.text);
                if let Some(result) = &pou.result {
                    self.word(":");
                    self.ty(result);
                }
                if let Some(base) = &pou.extends {
                    self.word("EXTENDS");
                    self.word(&base.text);
                }
                if !pou.implements.is_empty() {
                    self.word("IMPLEMENTS");
                    self.list(&pou.implements, |p, name| p.word(&name.text));
                }
                pou.sections.iter().for_each(|s| self.section(s));
                self.members(&pou.methods, &pou.properties);
                self.body(&pou.body);
                self.word(&format!("END_{}", pou.kind.text()));
            }
        }
    }
}

/// The first difference between the source and its syntax tree. Only for a source that can be
/// read.
pub fn difference(text: &str) -> Option<String> {
    let parsed = parse(FileId(0), text);
    if !parsed.problems.is_empty() {
        return None;
    }
    let mut printer = Printer {
        text,
        words: Vec::new(),
    };
    parsed.parts.iter().for_each(|part| printer.part(part));
    let (source, tree) = (words(text), printer.words);
    if source == tree {
        return None;
    }
    let same = source.iter().zip(&tree).take_while(|(a, b)| a == b).count();
    let near = |words: &[String]| {
        let words = words.iter().skip(same.saturating_sub(4)).take(9);
        words.cloned().collect::<Vec<_>>().join(" ")
    };
    Some(format!(
        "source: {}\ntree:   {}",
        near(&source),
        near(&tree)
    ))
}
